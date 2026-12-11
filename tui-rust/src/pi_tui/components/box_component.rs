//! Port de `components/box.ts`.

use super::{identity_fn, ThemeFn};
use crate::pi_tui::tui::{Component, Container, InputContext, TuiMouseEvent, TuiMouseEventResult};
use crate::pi_tui::utils;
use std::time::Instant;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BorderSides {
    pub top: bool,
    pub right: bool,
    pub bottom: bool,
    pub left: bool,
}

impl BorderSides {
    pub fn all() -> Self {
        Self {
            top: true,
            right: true,
            bottom: true,
            left: true,
        }
    }
    pub fn none() -> Self {
        Self {
            top: false,
            right: false,
            bottom: false,
            left: false,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BorderStyle {
    Single,
    Rounded,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct BoxPadding {
    pub top: usize,
    pub right: usize,
    pub bottom: usize,
    pub left: usize,
}

pub struct BoxOptions {
    pub border: BorderSides,
    pub border_style: BorderStyle,
    pub border_color: ThemeFn,
    pub title: Option<String>,
    pub padding: BoxPadding,
}

impl Default for BoxOptions {
    fn default() -> Self {
        Self {
            border: BorderSides::none(),
            border_style: BorderStyle::Single,
            border_color: identity_fn(),
            title: None,
            padding: BoxPadding::default(),
        }
    }
}

struct Glyphs {
    tl: &'static str,
    horiz: &'static str,
    tr: &'static str,
    vert: &'static str,
    br: &'static str,
    bl: &'static str,
}

fn glyphs(style: BorderStyle) -> Glyphs {
    match style {
        BorderStyle::Single => Glyphs {
            tl: "┌",
            horiz: "─",
            tr: "┐",
            vert: "│",
            br: "┘",
            bl: "└",
        },
        BorderStyle::Rounded => Glyphs {
            tl: "╭",
            horiz: "─",
            tr: "╮",
            vert: "│",
            br: "╯",
            bl: "╰",
        },
    }
}

pub fn is_image_line(line: &str) -> bool {
    line.contains("\x1b_G") || line.contains("\x1b]1337;")
}

pub struct BoxComponent {
    inner: Container,
    border: BorderSides,
    border_style: BorderStyle,
    border_color: ThemeFn,
    title: Option<String>,
    padding: BoxPadding,
}

impl BoxComponent {
    pub fn new(options: BoxOptions) -> Self {
        Self {
            inner: Container::new(),
            border: options.border,
            border_style: options.border_style,
            border_color: options.border_color,
            title: options.title,
            padding: options.padding,
        }
    }

    pub fn add_child(&mut self, child: Box<dyn Component>) {
        self.inner.add_child(child);
    }

    pub fn remove_child(&mut self, id: usize) -> bool {
        self.inner.remove_child(id)
    }

    pub fn clear(&mut self) {
        self.inner.clear();
    }

    pub fn set_title(&mut self, title: Option<String>) {
        self.title = title;
        self.inner.invalidate();
    }

    fn left_inset(&self) -> usize {
        (self.border.left as usize) + self.padding.left
    }
    fn right_inset(&self) -> usize {
        (self.border.right as usize) + self.padding.right
    }
    fn top_inset(&self) -> usize {
        (self.border.top as usize) + self.padding.top
    }
    fn bottom_inset(&self) -> usize {
        (self.border.bottom as usize) + self.padding.bottom
    }

    fn top_border_row(&self, width: usize) -> String {
        let g = glyphs(self.border_style);
        let run = width.saturating_sub(2);
        let title = self.title.as_deref().unwrap_or("");
        let title_part = if title.is_empty() {
            String::new()
        } else {
            utils::truncate_to_width(title, run, "", false)
        };
        let fill_len = run.saturating_sub(utils::visible_width(&title_part));
        let plain = format!("{}{}{}{}", g.tl, title_part, g.horiz.repeat(fill_len), g.tr);
        (self.border_color)(&plain)
    }

    fn bottom_border_row(&self, width: usize) -> String {
        let g = glyphs(self.border_style);
        let run = width.saturating_sub(2);
        let plain = format!("{}{}{}", g.bl, g.horiz.repeat(run), g.br);
        (self.border_color)(&plain)
    }

    fn body_row(&self, content: &str, inner_width: usize, width: usize) -> String {
        if is_image_line(content) {
            return content.to_string();
        }
        let g = glyphs(self.border_style);
        let left = if self.border.left {
            (self.border_color)(g.vert)
        } else {
            String::new()
        };
        let right = if self.border.right {
            (self.border_color)(g.vert)
        } else {
            String::new()
        };
        let truncated = utils::truncate_to_width(content, inner_width, "...", true);
        let _ = width;
        format!(
            "{}{}{}{}{}",
            left,
            " ".repeat(self.padding.left),
            truncated,
            " ".repeat(self.padding.right),
            right
        )
    }
}

impl Component for BoxComponent {
    fn render(&mut self, width: usize) -> Vec<String> {
        let left = self.left_inset();
        let right = self.right_inset();
        let inner_width = width.saturating_sub(left + right);
        let child_lines = self.inner.render(inner_width.max(1));
        let has_vertical_border = self.border.left || self.border.right;
        let has_horizontal_border = self.border.top || self.border.bottom;
        if child_lines.is_empty()
            && !has_vertical_border
            && !has_horizontal_border
            && self.padding.top + self.padding.bottom == 0
        {
            return vec![];
        }
        let mut lines: Vec<String> = Vec::new();
        if self.border.top {
            lines.push(self.top_border_row(width));
        }
        for _ in 0..self.padding.top {
            lines.push(self.body_row("", inner_width, width));
        }
        for line in &child_lines {
            lines.push(self.body_row(line, inner_width, width));
        }
        for _ in 0..self.padding.bottom {
            lines.push(self.body_row("", inner_width, width));
        }
        if self.border.bottom {
            lines.push(self.bottom_border_row(width));
        }
        lines
    }

    fn handle_input(&mut self, data: &str, ctx: &InputContext) {
        self.inner.handle_input(data, ctx);
    }

    fn handle_mouse(&mut self, event: &TuiMouseEvent) -> Option<TuiMouseEventResult> {
        let li = self.left_inset();
        let ti = self.top_inset();
        if event.x < li || event.y < ti {
            return None;
        }
        let mut local = event.clone();
        local.x -= li;
        local.y -= ti;
        local.width = event.width.saturating_sub(li + self.right_inset());
        local.height = event.height.saturating_sub(ti + self.bottom_inset());
        let mut result = self.inner.handle_mouse(&local)?;
        if result.focus && result.focus_target.is_none() {
            result.focus_target = Some(self.id());
        }
        Some(result)
    }

    fn invalidate(&mut self) {
        self.inner.invalidate();
    }

    fn tick(&mut self, now: Instant, ctx: &InputContext) -> bool {
        self.inner.tick(now, ctx)
    }

    fn intrinsic_height(&mut self, width: usize) -> usize {
        self.render(width).len()
    }

    fn paint_layout(
        &mut self,
        ctx: &mut super::super::layout::LayoutCtx,
        x: usize,
        y: usize,
        width: usize,
        height: usize,
    ) {
        let id = self.id();
        ctx.record_box(id, x, y, width, height, 0);
        let g = glyphs(self.border_style);
        if self.border.top && height >= 1 && width >= 2 {
            let row = self.top_border_row(width);
            ctx.paint_line(x, y, &row);
        }
        if self.border.bottom && height >= 2 && width >= 2 {
            let row = self.bottom_border_row(width);
            ctx.paint_line(x, y + height - 1, &row);
        }
        let top_i = self.top_inset();
        let bottom_i = self.bottom_inset();
        if self.border.left || self.border.right {
            let start = y + (self.border.top as usize);
            let end = y + height.saturating_sub(self.border.bottom as usize);
            for row in start..end {
                if self.border.left {
                    let ch = (self.border_color)(g.vert);
                    ctx.paint_line(x, row, &ch);
                }
                if self.border.right && width >= 1 {
                    let ch = (self.border_color)(g.vert);
                    ctx.paint_line(x + width - 1, row, &ch);
                }
            }
        }
        let inner_h = height.saturating_sub(top_i + bottom_i);
        let inner_w = width.saturating_sub(self.left_inset() + self.right_inset());
        if inner_h > 0 && inner_w > 0 {
            self.inner
                .paint_layout(ctx, x + self.left_inset(), y + top_i, inner_w, inner_h);
        }
    }

    fn children_mut(&mut self) -> Vec<&mut dyn Component> {
        self.inner
            .children
            .iter_mut()
            .map(|c| &mut **c as &mut dyn Component)
            .collect()
    }

    fn children_ref(&self) -> Vec<&dyn Component> {
        self.inner
            .children
            .iter()
            .map(|c| &**c as &dyn Component)
            .collect()
    }

    fn set_focused_by_id(&mut self, id: usize, focused: bool) -> bool {
        if self.id() == id {
            return true;
        }
        self.inner.set_focused_by_id(id, focused)
    }

    fn clear_all_focus(&mut self) {
        self.inner.clear_all_focus();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pi_tui::components::text::Text;

    #[test]
    fn rounded_border_with_padding() {
        let mut b = BoxComponent::new(BoxOptions {
            border: BorderSides::all(),
            border_style: BorderStyle::Rounded,
            padding: BoxPadding {
                top: 0,
                right: 1,
                bottom: 0,
                left: 1,
            },
            ..Default::default()
        });
        b.add_child(Box::new(Text::new("hi", 0, 0)));
        let lines = b.render(8);
        assert_eq!(lines[0], "╭──────╮");
        assert_eq!(lines[1], "│ hi   │");
        assert_eq!(lines[2], "╰──────╯");
    }
}
