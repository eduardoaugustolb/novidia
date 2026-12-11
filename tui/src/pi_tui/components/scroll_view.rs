//! Port de `components/scroll-view.ts` (um único filho, follow-end, scrollbar).

use crate::pi_tui::layout::{scrollbar_geometry, LayoutCtx, ScrollInfo};
use crate::pi_tui::tui::{Component, InputContext, TuiMouseEvent, TuiMouseEventResult};
use crate::pi_tui::utils;
use std::rc::Rc;
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FollowMode {
    None,
    End,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OverscrollMode {
    Chain,
    Contain,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScrollbarMode {
    Hidden,
    Auto,
    Always,
}

pub struct ScrollViewOptions {
    pub axis: String,
    pub follow: FollowMode,
    pub primary: bool,
    pub overscroll: OverscrollMode,
    pub scrollbar: ScrollbarMode,
    pub scrollbar_track_style: String,
    pub scrollbar_thumb_style: String,
    pub scrollbar_hide_delay_ms: u64,
    pub on_scroll: Option<Rc<dyn Fn(usize)>>,
}

impl Default for ScrollViewOptions {
    fn default() -> Self {
        Self {
            axis: "vertical".to_string(),
            follow: FollowMode::None,
            primary: false,
            overscroll: OverscrollMode::Chain,
            scrollbar: ScrollbarMode::Hidden,
            scrollbar_track_style: "\x1b[90m·\x1b[39m".to_string(),
            scrollbar_thumb_style: "\x1b[37m·\x1b[39m".to_string(),
            scrollbar_hide_delay_ms: 1000,
            on_scroll: None,
        }
    }
}

pub struct ScrollView {
    child: Option<Box<dyn Component>>,
    pub scroll_top: usize,
    follow: FollowMode,
    following_end: bool,
    primary: bool,
    overscroll: OverscrollMode,
    scrollbar: ScrollbarMode,
    scrollbar_hide_delay_ms: u64,
    on_scroll: Option<Rc<dyn Fn(usize)>>,
    viewport_height: usize,
    content_height: usize,
    scrollbar_active: bool,
    last_activity: Option<Instant>,
    cached_content: Vec<String>,
    cached_width: usize,
}

impl ScrollView {
    pub fn new(child: Box<dyn Component>, options: ScrollViewOptions) -> Self {
        if options.axis != "vertical" {
            panic!("Unsupported ScrollView axis: {}", options.axis);
        }
        let following_end = options.follow == FollowMode::End;
        Self {
            child: Some(child),
            scroll_top: 0,
            follow: options.follow,
            following_end,
            primary: options.primary,
            overscroll: options.overscroll,
            scrollbar: options.scrollbar,
            scrollbar_hide_delay_ms: options.scrollbar_hide_delay_ms,
            on_scroll: options.on_scroll,
            viewport_height: 0,
            content_height: 0,
            scrollbar_active: false,
            last_activity: None,
            cached_content: Vec::new(),
            cached_width: 0,
        }
    }

    pub fn with_child(child: Box<dyn Component>) -> Self {
        Self::new(child, ScrollViewOptions::default())
    }

    pub fn add_child(&mut self, _child: Box<dyn Component>) {
        panic!("ScrollView has exactly one child");
    }

    pub fn remove_child(&mut self) {
        panic!("ScrollView has exactly one child");
    }

    pub fn clear(&mut self) {
        panic!("ScrollView has exactly one child");
    }

    pub fn set_child(&mut self, child: Box<dyn Component>) {
        self.child = Some(child);
        self.cached_content.clear();
    }

    pub fn child_mut(&mut self) -> Option<&mut Box<dyn Component>> {
        self.child.as_mut()
    }

    pub fn max_scroll_top(&self) -> usize {
        self.content_height.saturating_sub(self.viewport_height)
    }

    pub fn can_scroll(&self) -> bool {
        self.content_height > self.viewport_height
    }

    pub fn is_at_end(&self) -> bool {
        self.scroll_top >= self.max_scroll_top()
    }

    pub fn is_following_end(&self) -> bool {
        self.following_end
    }

    pub fn is_primary(&self) -> bool {
        self.primary
    }

    pub fn overscroll_mode(&self) -> OverscrollMode {
        self.overscroll
    }

    pub fn viewport_height(&self) -> usize {
        self.viewport_height
    }

    pub fn content_height(&self) -> usize {
        self.content_height
    }

    pub fn is_scrollbar_visible(&self) -> bool {
        match self.scrollbar {
            ScrollbarMode::Always => self.viewport_height > 0,
            ScrollbarMode::Auto => {
                self.can_scroll()
                    && self.last_activity.is_some_and(|t| {
                        t.elapsed() < Duration::from_millis(self.scrollbar_hide_delay_ms)
                    })
            }
            ScrollbarMode::Hidden => false,
        }
    }

    pub fn is_scrollbar_active(&self) -> bool {
        self.scrollbar_active
    }

    pub fn set_scrollbar(&mut self, mode: ScrollbarMode) {
        self.scrollbar = mode;
    }

    pub fn set_scrollbar_active(&mut self, active: bool) {
        self.scrollbar_active = active;
        if active {
            self.last_activity = Some(Instant::now());
        }
    }

    pub fn get_content_width(&self, width: usize) -> usize {
        if self.scrollbar == ScrollbarMode::Always && width > 1 {
            width - 1
        } else {
            width
        }
    }

    fn content_lines(&mut self, width: usize) -> Vec<String> {
        // Sem cache entre frames: o TS re-renderiza o filho a cada frame
        // (reveal da home, streaming e mudanças estruturais precisam aparecer).
        let content_width = self.get_content_width(width);
        let lines = match &mut self.child {
            Some(child) => child.render(content_width.max(1)),
            None => vec![],
        };
        self.content_height = lines.len();
        lines
    }

    fn apply_top(&mut self, new_top: usize, disable_follow: bool) -> bool {
        let clamped = new_top.min(self.max_scroll_top());
        let moved = clamped != self.scroll_top;
        self.scroll_top = clamped;
        if self.follow == FollowMode::End {
            if disable_follow {
                self.following_end = false;
            } else if self.is_at_end() {
                self.following_end = true;
            }
        }
        moved
    }

    pub fn scroll_to(&mut self, top: usize, disable_follow: bool) {
        if self.apply_top(top, disable_follow) {
            if let Some(cb) = &self.on_scroll {
                cb(self.scroll_top);
            }
        } else if disable_follow {
            self.following_end = false;
        }
    }

    /// Retorna o delta não consumido (para overscroll chaining).
    pub fn scroll_by(&mut self, delta: i32) -> i32 {
        if self.following_end && delta >= 0 {
            // Começa do máximo se seguindo o fim.
            self.scroll_top = self.max_scroll_top();
        }
        let start = self.scroll_top as i64;
        let requested = start + delta as i64;
        let clamped = requested.clamp(0, self.max_scroll_top() as i64);
        let actual = (clamped - start) as i32;
        self.scroll_to(clamped as usize, false);
        if delta < 0 {
            self.following_end = false;
        }
        delta - actual
    }

    pub fn scroll_by_delta(&mut self, delta: i32) -> i32 {
        self.scroll_by(delta)
    }

    pub fn scroll_to_start(&mut self) {
        self.scroll_to(0, false);
    }

    pub fn scroll_to_end(&mut self) {
        let max = self.max_scroll_top();
        self.scroll_to(max, false);
    }

    pub fn update_layout(&mut self, content_height: usize, viewport_height: usize) {
        self.content_height = content_height;
        self.viewport_height = viewport_height;
        if self.following_end || self.scroll_top > self.max_scroll_top() {
            self.scroll_top = self.max_scroll_top();
        }
    }

    fn refresh_content(&mut self, width: usize) {
        let lines = self.content_lines(width);
        self.content_height = lines.len();
    }
}

impl Component for ScrollView {
    fn render(&mut self, width: usize) -> Vec<String> {
        let content_width = self.get_content_width(width);
        let mut lines = self.content_lines(width);
        self.content_height = lines.len();
        let _ = content_width;
        if self.scrollbar == ScrollbarMode::Always {
            for line in &mut lines {
                let w = utils::visible_width(line);
                if w < content_width {
                    line.push_str(&" ".repeat(content_width - w));
                }
                line.push(' ');
            }
        }
        lines
    }

    fn handle_input(&mut self, data: &str, ctx: &InputContext) {
        if let Some(child) = &mut self.child {
            child.handle_input(data, ctx);
        }
    }

    fn handle_mouse(&mut self, event: &TuiMouseEvent) -> Option<TuiMouseEventResult> {
        let child = self.child.as_mut()?;
        let mut local = event.clone();
        local.y += self.scroll_top;
        local.height = self.content_height;
        let mut result = child.handle_mouse(&local)?;
        if result.focus && result.focus_target.is_none() {
            result.focus_target = Some(self.id());
        }
        Some(result)
    }

    fn invalidate(&mut self) {
        self.cached_content.clear();
        self.cached_width = 0;
        if let Some(child) = &mut self.child {
            child.invalidate();
        }
    }

    fn tick(&mut self, now: Instant, ctx: &InputContext) -> bool {
        match &mut self.child {
            Some(child) => child.tick(now, ctx),
            None => false,
        }
    }

    fn intrinsic_height(&mut self, width: usize) -> usize {
        self.refresh_content(width);
        self.content_height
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
        let _content_width = self.get_content_width(width);
        let lines = self.content_lines(width);
        self.content_height = lines.len();
        self.update_layout(self.content_height, height);
        ctx.record_box(id, x, y, width, height, self.scroll_top);
        if self.primary && ctx.primary_scroll_id.is_none() {
            ctx.primary_scroll_id = Some(id);
        }
        for row in 0..height {
            let content_row = self.scroll_top + row;
            if content_row < lines.len() {
                ctx.paint_line(x, y + row, &lines[content_row]);
            }
        }
        if self.is_scrollbar_visible() && height > 0 && width > 0 {
            let (thumb_top_rel, thumb_height, max_top) =
                scrollbar_geometry(height, self.content_height, self.scroll_top);
            let info = ScrollInfo {
                id,
                x,
                y,
                width,
                height,
                content_height: self.content_height,
                scroll_top: self.scroll_top,
                column: x + width - 1,
                track_top: y,
                track_height: height,
                thumb_top: thumb_top_rel,
                thumb_height,
                max_scroll_top: max_top,
            };
            ctx.scroll_views.push(info.clone());
            let active = self.scrollbar_active;
            ctx.paint_scrollbar(&info, active);
        } else {
            // Registra mesmo invisível para roteamento de wheel (TS mantém
            // o ScrollView acessível via getScrollViewsAt).
            ctx.scroll_views.push(ScrollInfo {
                id,
                x,
                y,
                width,
                height,
                content_height: self.content_height,
                scroll_top: self.scroll_top,
                column: x + width.saturating_sub(1),
                track_top: y,
                track_height: height,
                thumb_top: 0,
                thumb_height: 0,
                max_scroll_top: self.max_scroll_top(),
            });
        }
    }

    fn children_mut(&mut self) -> Vec<&mut dyn Component> {
        match &mut self.child {
            Some(c) => vec![&mut **c as &mut dyn Component],
            None => vec![],
        }
    }

    fn children_ref(&self) -> Vec<&dyn Component> {
        match &self.child {
            Some(c) => vec![&**c as &dyn Component],
            None => vec![],
        }
    }

    fn set_focused_by_id(&mut self, id: usize, focused: bool) -> bool {
        if self.id() == id {
            return true;
        }
        match &mut self.child {
            Some(c) => c.set_focused_by_id(id, focused),
            None => false,
        }
    }

    fn clear_all_focus(&mut self) {
        if let Some(c) = &mut self.child {
            c.clear_all_focus();
        }
    }

    fn scroll_by(&mut self, delta: i32) -> Option<i32> {
        Some(self.scroll_by_delta(delta))
    }

    fn scroll_to_top_of(&mut self) -> bool {
        self.scroll_to_start();
        true
    }

    fn scroll_to_end_of(&mut self) -> bool {
        self.scroll_to_end();
        true
    }

    fn is_at_end_of(&self) -> bool {
        self.is_at_end()
    }

    fn can_scroll_of(&self) -> bool {
        self.can_scroll()
    }

    fn scroll_to_position_of(&mut self, top: usize, disable_follow: bool) -> bool {
        self.scroll_to(top, disable_follow);
        true
    }

    fn is_following_end_of(&self) -> bool {
        self.is_following_end()
    }

    fn set_scrollbar_active_of(&mut self, active: bool) -> bool {
        self.set_scrollbar_active(active);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pi_tui::components::text::Text;

    #[test]
    fn follow_end_and_unconsumed() {
        let mut sv = ScrollView::new(
            Box::new(Text::new("a\nb\nc\nd\ne", 0, 0)),
            ScrollViewOptions {
                follow: FollowMode::End,
                ..Default::default()
            },
        );
        sv.update_layout(5, 2);
        assert_eq!(sv.scroll_top, 3);
        assert_eq!(sv.scroll_by(10), 10);
        assert_eq!(sv.scroll_by(-1), 0);
        assert!(!sv.is_following_end());
        assert!(sv.can_scroll());
    }
}
