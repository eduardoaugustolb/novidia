//! Port de `pi-tui/tui.ts`: contrato `Component`, `Container`, foco,
//! listeners de input, overlays e helpers de cursor/compósito.
//!
//! Diferenças estruturais internas (comportamento externo idêntico):
//! - callbacks `ui.requestRender` viram `RequestRenderFn` (`Rc<dyn Fn(bool)>`);
//! - componentes manipulados pelo app vivem em `Shared<T>` (`Rc<RefCell<T>>`),
//!   e o foco é por id numérico (ponteiro do objeto), como a identidade de
//!   referência faz no TS.

use super::keybindings::KeybindingsManager;
use super::terminal_colors::TerminalColors;
use super::utils;
use std::cell::RefCell;
use std::rc::Rc;
use std::time::Instant;

pub const CURSOR_MARKER: &str = "\x1b_pi:c\x07";
pub const FAKE_CURSOR_START: &str = "\x1b_pi:fc\x07";
pub const FAKE_CURSOR_END: &str = "\x1b_pi:/fc\x07";
pub const SEGMENT_RESET: &str = "\x1b[0m\x1b]8;;\x07";

pub fn render_fake_cursor(text: &str) -> String {
    format!("{}{}{}", FAKE_CURSOR_START, text, FAKE_CURSOR_END)
}

// ---------------------------------------------------------------------------
// Mouse
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TuiMouseEventType {
    Press,
    Release,
    Move,
    Drag,
    Click,
    Wheel,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TuiMouseButton {
    Left,
    Middle,
    Right,
    None,
}

#[derive(Debug, Clone)]
pub struct TuiMouseEvent {
    pub typ: TuiMouseEventType,
    pub button: TuiMouseButton,
    /// Coordenadas locais ao componente (0-based).
    pub x: usize,
    pub y: usize,
    /// Coordenadas de tela (0-based).
    pub screen_x: usize,
    pub screen_y: usize,
    pub width: usize,
    pub height: usize,
    pub shift: bool,
    pub alt: bool,
    pub ctrl: bool,
    pub wheel_delta: Option<i32>,
    pub click_count: Option<u32>,
}

#[derive(Debug, Clone, Default)]
pub struct TuiMouseEventResult {
    pub handled: bool,
    pub capture: bool,
    pub focus: bool,
    /// Default: false para move/release, true para press/click/drag/wheel.
    pub render: Option<bool>,
    pub focus_target: Option<usize>,
}

impl TuiMouseEventResult {
    pub fn handled() -> Self {
        Self {
            handled: true,
            ..Default::default()
        }
    }
    /// Render efetivo após aplicar o default por tipo de evento.
    pub fn should_render(&self, typ: TuiMouseEventType) -> bool {
        self.render.unwrap_or(matches!(
            typ,
            TuiMouseEventType::Press
                | TuiMouseEventType::Click
                | TuiMouseEventType::Drag
                | TuiMouseEventType::Wheel
        ))
    }
}

#[derive(Debug, Clone)]
pub struct TuiMouseDispatchTarget {
    pub component_id: usize,
    pub origin_x: usize,
    pub origin_y: usize,
    pub width: usize,
    pub height: usize,
}

/// Espelha `dispatchMouseEvent` do TS.
pub fn dispatch_mouse_event(
    component: &mut dyn Component,
    event: &TuiMouseEvent,
) -> Option<(TuiMouseEventResult, TuiMouseDispatchTarget)> {
    let result = component.handle_mouse(event)?;
    let forwarded = result.focus_target.is_some();
    if !result.handled && !result.capture && !result.focus && !forwarded {
        return None;
    }
    let target = TuiMouseDispatchTarget {
        component_id: component.id(),
        origin_x: event.screen_x.saturating_sub(event.x),
        origin_y: event.screen_y.saturating_sub(event.y),
        width: event.width,
        height: event.height,
    };
    Some((result, target))
}

/// Recalcula coordenadas locais de um evento retargeted (TS `retargetMouseEvent`).
pub fn retarget_mouse_event(
    target: &TuiMouseDispatchTarget,
    event: &TuiMouseEvent,
) -> TuiMouseEvent {
    let mut ev = event.clone();
    ev.x = event.screen_x.saturating_sub(target.origin_x);
    ev.y = event.screen_y.saturating_sub(target.origin_y);
    ev.width = target.width;
    ev.height = target.height;
    ev
}

// ---------------------------------------------------------------------------
// Component
// ---------------------------------------------------------------------------

pub type RequestRenderFn = Rc<dyn Fn(bool)>;

pub struct InputContext {
    pub kb: Rc<KeybindingsManager>,
    pub request_render: RequestRenderFn,
}

pub trait Component {
    fn render(&mut self, width: usize) -> Vec<String>;

    fn handle_input(&mut self, _data: &str, _ctx: &InputContext) {}

    fn handle_mouse(&mut self, _event: &TuiMouseEvent) -> Option<TuiMouseEventResult> {
        None
    }

    fn invalidate(&mut self) {}

    fn is_focused(&self) -> bool {
        false
    }

    fn set_focused(&mut self, _focused: bool) {}

    fn wants_key_release(&self) -> bool {
        false
    }

    fn captures_viewport_input(&self) -> bool {
        false
    }

    /// Chamado pelo loop (a cada ~16 ms). Retorna true se quer re-render.
    /// Equivale aos timers internos dos componentes TS (Loader, HomeView…).
    fn tick(&mut self, _now: Instant, _ctx: &InputContext) -> bool {
        false
    }

    /// Altura intrínseca na largura dada (layout). Default: linhas do render.
    fn intrinsic_height(&mut self, width: usize) -> usize {
        self.render(width).len()
    }

    /// Pinta no frame de layout. Default: render simples recortado no retângulo,
    /// registrando a caixa para hit-testing de mouse.
    fn paint_layout(
        &mut self,
        ctx: &mut super::layout::LayoutCtx,
        x: usize,
        y: usize,
        width: usize,
        height: usize,
    ) {
        let lines = self.render(width);
        let id = self.id();
        ctx.record_box(id, x, y, width, height, 0);
        for (i, line) in lines.iter().enumerate() {
            if i >= height {
                break;
            }
            ctx.paint_line(x, y + i, line);
        }
    }

    /// Filhos para travessia (containers sobrescrevem; folhas retornam vazio).
    fn children_mut(&mut self) -> Vec<&mut dyn Component> {
        vec![]
    }

    fn children_ref(&self) -> Vec<&dyn Component> {
        vec![]
    }

    /// Operações roteadas por id (a busca por referência não atravessa
    /// `RefCell`; cada container delega escopando o borrow).
    fn handle_input_by_id(&mut self, id: usize, data: &str, ctx: &InputContext) -> bool {
        if self.id() == id {
            self.handle_input(data, ctx);
            return true;
        }
        for child in self.children_mut() {
            if child.handle_input_by_id(id, data, ctx) {
                return true;
            }
        }
        false
    }

    fn is_focused_by_id(&self, id: usize) -> bool {
        if self.id() == id && self.is_focused() {
            return true;
        }
        self.children_ref().iter().any(|c| c.is_focused_by_id(id))
    }

    fn wants_key_release_by_id(&self, id: usize) -> bool {
        if self.id() == id && self.wants_key_release() {
            return true;
        }
        self.children_ref()
            .iter()
            .any(|c| c.wants_key_release_by_id(id))
    }

    fn captures_viewport_by_id(&self, id: usize) -> bool {
        if self.id() == id && self.captures_viewport_input() {
            return true;
        }
        self.children_ref()
            .iter()
            .any(|c| c.captures_viewport_by_id(id))
    }

    fn handle_mouse_by_id(
        &mut self,
        id: usize,
        event: &TuiMouseEvent,
    ) -> Option<TuiMouseEventResult> {
        if self.id() == id {
            return self.handle_mouse(event);
        }
        for child in self.children_mut() {
            if let Some(r) = child.handle_mouse_by_id(id, event) {
                return Some(r);
            }
        }
        None
    }

    fn scroll_by_id(&mut self, id: usize, delta: i32) -> Option<i32> {
        if self.id() == id {
            return self.scroll_by(delta);
        }
        for child in self.children_mut() {
            if let Some(r) = child.scroll_by_id(id, delta) {
                return Some(r);
            }
        }
        None
    }

    fn scroll_to_top_by_id(&mut self, id: usize) -> bool {
        if self.id() == id {
            return self.scroll_to_top_of();
        }
        self.children_mut()
            .iter_mut()
            .any(|c| c.scroll_to_top_by_id(id))
    }

    fn scroll_to_end_by_id(&mut self, id: usize) -> bool {
        if self.id() == id {
            return self.scroll_to_end_of();
        }
        self.children_mut()
            .iter_mut()
            .any(|c| c.scroll_to_end_by_id(id))
    }

    fn is_at_end_by_id(&self, id: usize) -> bool {
        if self.id() == id {
            return self.is_at_end_of();
        }
        self.children_ref().iter().all(|c| c.is_at_end_by_id(id))
    }

    fn can_scroll_by_id(&self, id: usize) -> bool {
        if self.id() == id && self.can_scroll_of() {
            return true;
        }
        self.children_ref().iter().any(|c| c.can_scroll_by_id(id))
    }

    fn render_by_id(&mut self, id: usize, width: usize) -> Option<Vec<String>> {
        if self.id() == id {
            return Some(self.render(width));
        }
        for child in self.children_mut() {
            if let Some(r) = child.render_by_id(id, width) {
                return Some(r);
            }
        }
        None
    }

    fn scroll_to_position_of(&mut self, _top: usize, _disable_follow: bool) -> bool {
        false
    }

    fn scroll_to_by_id(&mut self, id: usize, top: usize, disable_follow: bool) -> bool {
        if self.id() == id {
            return self.scroll_to_position_of(top, disable_follow);
        }
        self.children_mut()
            .iter_mut()
            .any(|c| c.scroll_to_by_id(id, top, disable_follow))
    }

    fn is_following_end_of(&self) -> bool {
        false
    }

    fn is_following_end_by_id(&self, id: usize) -> bool {
        if self.id() == id {
            return self.is_following_end_of();
        }
        self.children_ref()
            .iter()
            .any(|c| c.is_following_end_by_id(id))
    }

    fn set_scrollbar_active_of(&mut self, _active: bool) -> bool {
        false
    }

    fn set_scrollbar_active_by_id(&mut self, id: usize, active: bool) -> bool {
        if self.id() == id {
            return self.set_scrollbar_active_of(active);
        }
        self.children_mut()
            .iter_mut()
            .any(|c| c.set_scrollbar_active_by_id(id, active))
    }

    fn set_focused_by_id(&mut self, id: usize, focused: bool) -> bool {
        if self.id() == id {
            self.set_focused(focused);
            return true;
        }
        for child in self.children_mut() {
            if child.set_focused_by_id(id, focused) {
                return true;
            }
        }
        false
    }

    fn clear_all_focus(&mut self) {
        self.set_focused(false);
        for child in self.children_mut() {
            child.clear_all_focus();
        }
    }

    /// Operações de ScrollView (defaults = não rolável).
    fn scroll_by(&mut self, _delta: i32) -> Option<i32> {
        None
    }
    fn scroll_to_top_of(&mut self) -> bool {
        false
    }
    fn scroll_to_end_of(&mut self) -> bool {
        false
    }
    fn is_at_end_of(&self) -> bool {
        true
    }
    fn can_scroll_of(&self) -> bool {
        false
    }

    fn id(&self) -> usize {
        std::ptr::from_ref(self) as *const () as usize
    }
}

/// Wrapper `Rc<RefCell<T>>` para o app manter handles de componentes da árvore.
pub struct Shared<T: Component>(pub Rc<RefCell<T>>);

impl<T: Component> Shared<T> {
    pub fn new(inner: T) -> Self {
        Self(Rc::new(RefCell::new(inner)))
    }
    pub fn clone_handle(&self) -> Rc<RefCell<T>> {
        self.0.clone()
    }
    pub fn id_of(rc: &Rc<RefCell<T>>) -> usize {
        // id() usa o endereço do trait object; para o Shared usamos o endereço
        // do RefCell como identidade estável do handle.
        Rc::as_ptr(rc) as *const () as usize
    }
}

impl<T: Component> Component for Shared<T> {
    fn render(&mut self, width: usize) -> Vec<String> {
        self.0.borrow_mut().render(width)
    }
    fn handle_input(&mut self, data: &str, ctx: &InputContext) {
        self.0.borrow_mut().handle_input(data, ctx)
    }
    fn handle_mouse(&mut self, event: &TuiMouseEvent) -> Option<TuiMouseEventResult> {
        self.0.borrow_mut().handle_mouse(event)
    }
    fn invalidate(&mut self) {
        self.0.borrow_mut().invalidate()
    }
    fn is_focused(&self) -> bool {
        self.0.borrow().is_focused()
    }
    fn set_focused(&mut self, focused: bool) {
        self.0.borrow_mut().set_focused(focused)
    }
    fn tick(&mut self, now: Instant, ctx: &InputContext) -> bool {
        self.0.borrow_mut().tick(now, ctx)
    }
    fn intrinsic_height(&mut self, width: usize) -> usize {
        self.0.borrow_mut().intrinsic_height(width)
    }
    fn paint_layout(
        &mut self,
        ctx: &mut super::layout::LayoutCtx,
        x: usize,
        y: usize,
        width: usize,
        height: usize,
    ) {
        self.0.borrow_mut().paint_layout(ctx, x, y, width, height)
    }
    fn handle_input_by_id(&mut self, id: usize, data: &str, ctx: &InputContext) -> bool {
        if self.id() == id {
            self.0.borrow_mut().handle_input(data, ctx);
            return true;
        }
        self.0.borrow_mut().handle_input_by_id(id, data, ctx)
    }
    fn is_focused_by_id(&self, id: usize) -> bool {
        if self.id() == id {
            return self.0.borrow().is_focused();
        }
        self.0.borrow().is_focused_by_id(id)
    }
    fn wants_key_release_by_id(&self, id: usize) -> bool {
        if self.id() == id {
            return self.0.borrow().wants_key_release();
        }
        self.0.borrow().wants_key_release_by_id(id)
    }
    fn captures_viewport_by_id(&self, id: usize) -> bool {
        if self.id() == id {
            return self.0.borrow().captures_viewport_input();
        }
        self.0.borrow().captures_viewport_by_id(id)
    }
    fn handle_mouse_by_id(
        &mut self,
        id: usize,
        event: &TuiMouseEvent,
    ) -> Option<TuiMouseEventResult> {
        if self.id() == id {
            return self.0.borrow_mut().handle_mouse(event);
        }
        self.0.borrow_mut().handle_mouse_by_id(id, event)
    }
    fn scroll_by_id(&mut self, id: usize, delta: i32) -> Option<i32> {
        if self.id() == id {
            return self.0.borrow_mut().scroll_by(delta);
        }
        self.0.borrow_mut().scroll_by_id(id, delta)
    }
    fn scroll_to_top_by_id(&mut self, id: usize) -> bool {
        if self.id() == id {
            return self.0.borrow_mut().scroll_to_top_of();
        }
        self.0.borrow_mut().scroll_to_top_by_id(id)
    }
    fn scroll_to_end_by_id(&mut self, id: usize) -> bool {
        if self.id() == id {
            return self.0.borrow_mut().scroll_to_end_of();
        }
        self.0.borrow_mut().scroll_to_end_by_id(id)
    }
    fn is_at_end_by_id(&self, id: usize) -> bool {
        if self.id() == id {
            return self.0.borrow().is_at_end_of();
        }
        self.0.borrow().is_at_end_by_id(id)
    }
    fn can_scroll_by_id(&self, id: usize) -> bool {
        if self.id() == id {
            return self.0.borrow().can_scroll_of();
        }
        self.0.borrow().can_scroll_by_id(id)
    }
    fn render_by_id(&mut self, id: usize, width: usize) -> Option<Vec<String>> {
        if self.id() == id {
            return Some(self.0.borrow_mut().render(width));
        }
        self.0.borrow_mut().render_by_id(id, width)
    }
    fn scroll_to_by_id(&mut self, id: usize, top: usize, disable_follow: bool) -> bool {
        if self.id() == id {
            return self
                .0
                .borrow_mut()
                .scroll_to_position_of(top, disable_follow);
        }
        self.0.borrow_mut().scroll_to_by_id(id, top, disable_follow)
    }
    fn is_following_end_by_id(&self, id: usize) -> bool {
        if self.id() == id {
            return self.0.borrow().is_following_end_of();
        }
        self.0.borrow().is_following_end_by_id(id)
    }
    fn set_scrollbar_active_by_id(&mut self, id: usize, active: bool) -> bool {
        if self.id() == id {
            return self.0.borrow_mut().set_scrollbar_active_of(active);
        }
        self.0.borrow_mut().set_scrollbar_active_by_id(id, active)
    }
    fn set_focused_by_id(&mut self, id: usize, focused: bool) -> bool {
        if self.id() == id {
            self.set_focused(focused);
            return true;
        }
        // O id de um Shared é o endereço do Rc (ver Shared::id_of): roteia
        // para o inner quando o alvo é este handle.
        if id == Rc::as_ptr(&self.0) as *const () as usize {
            self.0.borrow_mut().set_focused(focused);
            return true;
        }
        self.0.borrow_mut().set_focused_by_id(id, focused)
    }
    fn clear_all_focus(&mut self) {
        self.0.borrow_mut().clear_all_focus()
    }
    fn scroll_by(&mut self, delta: i32) -> Option<i32> {
        self.0.borrow_mut().scroll_by(delta)
    }
    fn scroll_to_top_of(&mut self) -> bool {
        self.0.borrow_mut().scroll_to_top_of()
    }
    fn scroll_to_end_of(&mut self) -> bool {
        self.0.borrow_mut().scroll_to_end_of()
    }
    fn is_at_end_of(&self) -> bool {
        self.0.borrow().is_at_end_of()
    }
    fn can_scroll_of(&self) -> bool {
        self.0.borrow().can_scroll_of()
    }
    fn id(&self) -> usize {
        Rc::as_ptr(&self.0) as *const () as usize
    }
}

// ---------------------------------------------------------------------------
// Container
// ---------------------------------------------------------------------------

pub struct Container {
    pub children: Vec<Box<dyn Component>>,
    last_width: usize,
    last_lines: Vec<String>,
    child_ranges: Vec<(usize, usize)>, // (start_row, height) por filho
    has_last: bool,
}

impl Container {
    pub fn new() -> Self {
        Self {
            children: Vec::new(),
            last_width: 0,
            last_lines: Vec::new(),
            child_ranges: Vec::new(),
            has_last: false,
        }
    }

    pub fn add_child(&mut self, child: Box<dyn Component>) {
        self.children.push(child);
        self.has_last = false;
    }

    pub fn remove_child(&mut self, id: usize) -> bool {
        if let Some(pos) = self.children.iter().position(|c| c.id() == id) {
            self.children.remove(pos);
            self.has_last = false;
            true
        } else {
            false
        }
    }

    pub fn clear(&mut self) {
        self.children.clear();
        self.has_last = false;
    }

    pub fn len(&self) -> usize {
        self.children.len()
    }

    pub fn is_empty(&self) -> bool {
        self.children.is_empty()
    }
}

impl Default for Container {
    fn default() -> Self {
        Self::new()
    }
}

impl Component for Container {
    fn render(&mut self, width: usize) -> Vec<String> {
        let width = width.max(1);
        let mut lines: Vec<String> = Vec::new();
        let mut ranges: Vec<(usize, usize)> = Vec::with_capacity(self.children.len());
        for child in &mut self.children {
            let child_lines = child.render(width);
            ranges.push((lines.len(), child_lines.len()));
            lines.extend(child_lines);
        }
        // Reuso de identidade no TS vira igualdade de conteúdo aqui: se nada
        // mudou, devolvemos as linhas anteriores (mesmo resultado externo).
        if self.has_last && self.last_width == width && self.last_lines == lines {
            return self.last_lines.clone();
        }
        self.last_width = width;
        self.last_lines = lines.clone();
        self.child_ranges = ranges;
        self.has_last = true;
        lines
    }

    fn handle_mouse(&mut self, event: &TuiMouseEvent) -> Option<TuiMouseEventResult> {
        if event.y >= self.last_lines.len() && self.has_last {
            return None;
        }
        if !self.has_last || self.last_width != event.width {
            let _ = self.render(event.width.max(1));
        }
        for (idx, &(start, height)) in self.child_ranges.iter().enumerate() {
            if event.y >= start && event.y < start + height {
                let mut local = event.clone();
                local.y -= start;
                local.height = height;
                let child = &mut self.children[idx];
                let (mut result, _target) = dispatch_mouse_event(child, &local)?;
                if result.focus && result.focus_target.is_none() {
                    result.focus_target = Some(self.id());
                }
                return Some(result);
            }
        }
        None
    }

    fn invalidate(&mut self) {
        self.has_last = false;
        for child in &mut self.children {
            child.invalidate();
        }
    }

    fn tick(&mut self, now: Instant, ctx: &InputContext) -> bool {
        let mut dirty = false;
        for child in &mut self.children {
            dirty |= child.tick(now, ctx);
        }
        dirty
    }

    fn children_mut(&mut self) -> Vec<&mut dyn Component> {
        self.children
            .iter_mut()
            .map(|c| &mut **c as &mut dyn Component)
            .collect()
    }

    fn children_ref(&self) -> Vec<&dyn Component> {
        self.children
            .iter()
            .map(|c| &**c as &dyn Component)
            .collect()
    }

    fn set_focused_by_id(&mut self, id: usize, focused: bool) -> bool {
        for child in &mut self.children {
            if child.set_focused_by_id(id, focused) {
                return true;
            }
        }
        false
    }

    fn clear_all_focus(&mut self) {
        for child in &mut self.children {
            child.clear_all_focus();
        }
    }

    fn paint_layout(
        &mut self,
        ctx: &mut super::layout::LayoutCtx,
        x: usize,
        y: usize,
        width: usize,
        height: usize,
    ) {
        let id = self.id();
        ctx.record_box(id, x, y, width, height, 0);
        let mut row = y;
        for child in &mut self.children {
            let remaining = height.saturating_sub(row - y);
            let child_h = child.intrinsic_height(width).min(remaining);
            child.paint_layout(ctx, x, row, width, child_h);
            row += child_h;
            if row - y >= height {
                break;
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Cursor helpers
// ---------------------------------------------------------------------------

/// Posição do cursor via marcador APC, varrendo de baixo para cima apenas
/// as últimas `height` linhas (TS `extractCursorPosition`).
/// Remove todos os marcadores da linha vencedora.
pub fn extract_cursor_position(lines: &mut [String], height: usize) -> Option<(usize, usize)> {
    let start = lines.len().saturating_sub(height.max(1));
    for idx in (start..lines.len()).rev() {
        if let Some(marker_pos) = lines[idx].find(CURSOR_MARKER) {
            let col = utils::visible_width(&lines[idx][..marker_pos]);
            let cleaned: String = lines[idx].replace(CURSOR_MARKER, "");
            lines[idx] = cleaned;
            return Some((idx, col));
        }
    }
    None
}

/// TS `resolveFakeCursors`: com cursor de hardware visível, fake cursor logo
/// após o CURSOR_MARKER é removido (texto mantido); demais viram reverse-video.
pub fn resolve_fake_cursors(lines: &mut [String], show_hardware_cursor: bool) {
    for line in lines.iter_mut() {
        if show_hardware_cursor && line.contains(CURSOR_MARKER) {
            // Remove apenas o par fake imediatamente após o marcador.
            let pattern = format!("{}{}", CURSOR_MARKER, FAKE_CURSOR_START);
            if let Some(pos) = line.find(&pattern) {
                let after_start = pos + pattern.len();
                if let Some(end_rel) = line[after_start..].find(FAKE_CURSOR_END) {
                    let inner = line[after_start..after_start + end_rel].to_string();
                    let replaced = format!(
                        "{}{}{}{}",
                        &line[..pos],
                        CURSOR_MARKER,
                        inner,
                        &line[after_start + end_rel + FAKE_CURSOR_END.len()..]
                    );
                    *line = replaced;
                }
            }
        }
        let resolved = line
            .replace(FAKE_CURSOR_START, "\x1b[7m")
            .replace(FAKE_CURSOR_END, "\x1b[27m");
        *line = resolved;
    }
}

/// TS `compositeTuiLine`: sobrepõe `overlay` em `base` a partir da coluna x.
pub fn composite_tui_line(base: &str, overlay: &str, x: usize, total_width: usize) -> String {
    if utils::visible_width(overlay) == 0 {
        return base.to_string();
    }
    let overlay_w = utils::visible_width(overlay);
    let before = utils::slice_by_column(base, 0, x, false);
    let pad_before = x.saturating_sub(utils::visible_width(&before));
    let after_start = x + overlay_w;
    let after_len = total_width.saturating_sub(after_start);
    let after = utils::slice_by_column(base, after_start, after_len, false);
    let joined = format!(
        "{}{}{}{}{}",
        before,
        " ".repeat(pad_before),
        SEGMENT_RESET,
        overlay,
        SEGMENT_RESET
    );
    let result = format!("{}{}", joined, after);
    utils::slice_by_column(&result, 0, total_width, false)
}

// ---------------------------------------------------------------------------
// Overlays
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum OverlayAnchor {
    #[default]
    Center,
    TopLeft,
    TopCenter,
    TopRight,
    MiddleLeft,
    MiddleRight,
    BottomLeft,
    BottomCenter,
    BottomRight,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct OverlayMargin {
    pub top: usize,
    pub right: usize,
    pub bottom: usize,
    pub left: usize,
}

#[derive(Debug, Clone)]
pub enum SizeValue {
    Absolute(usize),
    Percent(f64),
}

impl SizeValue {
    pub fn resolve(&self, reference: usize) -> usize {
        match self {
            SizeValue::Absolute(n) => *n,
            SizeValue::Percent(p) => (reference as f64 * p / 100.0).floor() as usize,
        }
    }
}

#[derive(Debug, Clone)]
pub struct OverlayOptions {
    pub width: Option<SizeValue>,
    pub min_width: Option<usize>,
    pub max_height: Option<SizeValue>,
    pub anchor: OverlayAnchor,
    pub offset_x: i32,
    pub offset_y: i32,
    pub row: Option<SizeValue>,
    pub col: Option<SizeValue>,
    pub margin: OverlayMargin,
    pub non_capturing: bool,
}

impl Default for OverlayOptions {
    fn default() -> Self {
        Self {
            width: None,
            min_width: None,
            max_height: None,
            anchor: OverlayAnchor::Center,
            offset_x: 0,
            offset_y: 0,
            row: None,
            col: None,
            margin: OverlayMargin::default(),
            non_capturing: false,
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct OverlayBounds {
    pub row: usize,
    pub col: usize,
    pub width: usize,
    pub height: usize,
}

pub struct OverlayEntry {
    pub component: Box<dyn Component>,
    pub options: OverlayOptions,
    pub pre_focus: Option<usize>,
    pub hidden: bool,
    pub focus_order: u64,
    pub bounds: Option<OverlayBounds>,
    pub last_lines: Vec<String>,
    pub last_box: Option<(usize, usize, usize, usize, usize)>, // row,col,w,h,line_offset
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InputListenerResult {
    Pass,
    Consume,
    Rewrite(String),
}

// ---------------------------------------------------------------------------
// TuiCore (TuiBase)
// ---------------------------------------------------------------------------

/// Flags de render compartilhadas com closures Rc (equivalente ao
/// agendamento por timers do TS, dirigido pelo loop principal).
#[derive(Default)]
pub struct RenderFlags {
    pub requested: std::sync::atomic::AtomicBool,
    pub force: std::sync::atomic::AtomicBool,
    pub focus_request: std::sync::Mutex<Option<Option<usize>>>,
}

impl RenderFlags {
    pub fn request(&self, force: bool) {
        self.requested
            .store(true, std::sync::atomic::Ordering::Relaxed);
        if force {
            self.force.store(true, std::sync::atomic::Ordering::Relaxed);
        }
    }
    pub fn request_focus(&self, id: Option<usize>) {
        *self.focus_request.lock().unwrap() = Some(id);
        self.requested
            .store(true, std::sync::atomic::Ordering::Relaxed);
    }
    pub fn take_focus(&self) -> Option<Option<usize>> {
        self.focus_request.lock().unwrap().take()
    }
    pub fn take(&self) -> Option<bool> {
        if self
            .requested
            .swap(false, std::sync::atomic::Ordering::Relaxed)
        {
            Some(self.force.swap(false, std::sync::atomic::Ordering::Relaxed))
        } else {
            None
        }
    }
}

pub type ColorSchemeChangeFn = Rc<dyn Fn(super::terminal_colors::TerminalColorScheme)>;

pub type InputListenerFn = Rc<dyn Fn(&str) -> InputListenerResult>;

pub struct TuiCore {
    pub layout_root: Option<Box<dyn Component>>,
    pub render_flags: Rc<RenderFlags>,
    pub children: Vec<Box<dyn Component>>,
    pub focused_id: Option<usize>,
    pub kb: Rc<KeybindingsManager>,
    pub request_render_fn: RequestRenderFn,
    pub listeners: Vec<InputListenerFn>,
    pub overlays: Vec<OverlayEntry>,
    pub show_hardware_cursor: bool,
    pub clear_on_shrink: bool,
    pub full_redraws: u64,
    pub content_changed: bool,
    pub terminal_colors: TerminalColors,
    pub on_terminal_color_scheme_change: Option<ColorSchemeChangeFn>,
    pending_color_queries: Vec<ColorQueryState>,
    overlay_focus_counter: u64,
    stopped: bool,
    /// Último render pedido (para throttle de 16 ms do requestRender normal).
    pub last_render_at: Option<Instant>,
    pub render_requested: bool,
    pub force_render_requested: bool,
    pub layout_effects: Vec<Rc<dyn Fn()>>,
}

struct ColorQueryState {
    replied: Vec<bool>, // 18 alvos: fg, bg, palette[16]
}

impl TuiCore {
    pub fn new(kb: Rc<KeybindingsManager>) -> Self {
        let render_flags = Rc::new(RenderFlags::default());
        let flags_clone = render_flags.clone();
        let request_render_fn: RequestRenderFn =
            Rc::new(move |force: bool| flags_clone.request(force));
        Self {
            layout_root: None,
            render_flags,
            children: Vec::new(),
            focused_id: None,
            kb,
            request_render_fn,
            listeners: Vec::new(),
            overlays: Vec::new(),
            show_hardware_cursor: false,
            clear_on_shrink: true,
            full_redraws: 0,
            content_changed: true,
            terminal_colors: TerminalColors::default(),
            on_terminal_color_scheme_change: None,
            pending_color_queries: Vec::new(),
            overlay_focus_counter: 0,
            stopped: false,
            last_render_at: None,
            render_requested: false,
            force_render_requested: false,
            layout_effects: Vec::new(),
        }
    }

    pub fn input_context(&self) -> InputContext {
        InputContext {
            kb: self.kb.clone(),
            request_render: self.request_render_fn.clone(),
        }
    }

    pub fn add_child(&mut self, child: Box<dyn Component>) {
        self.children.push(child);
    }

    pub fn remove_child(&mut self, id: usize) -> bool {
        if let Some(pos) = self.children.iter().position(|c| c.id() == id) {
            self.children.remove(pos);
            true
        } else {
            false
        }
    }

    pub fn clear_children(&mut self) {
        self.children.clear();
    }

    pub fn set_show_hardware_cursor(&mut self, show: bool) {
        self.show_hardware_cursor = show;
    }

    pub fn get_show_hardware_cursor(&self) -> bool {
        self.show_hardware_cursor
    }

    pub fn set_clear_on_shrink(&mut self, v: bool) {
        self.clear_on_shrink = v;
    }

    pub fn is_stopped(&self) -> bool {
        self.stopped
    }

    pub fn set_stopped(&mut self, v: bool) {
        self.stopped = v;
    }

    pub fn add_input_listener(&mut self, listener: InputListenerFn) {
        self.listeners.push(listener);
    }

    pub fn remove_input_listener(&mut self, listener: &InputListenerFn) {
        let ptr = Rc::as_ptr(listener);
        self.listeners
            .retain(|l| !std::ptr::addr_eq(Rc::as_ptr(l), ptr));
    }

    pub fn request_render(&mut self, force: bool) {
        if force {
            self.force_render_requested = true;
            self.render_requested = true;
            self.content_changed = true;
        } else {
            self.content_changed = true;
            self.render_requested = true;
        }
    }

    /// requestViewRender (scroll-only): não marca contentChanged.
    pub fn request_view_render(&mut self) {
        self.render_requested = true;
    }

    pub fn add_layout_effect(&mut self, effect: Rc<dyn Fn()>) {
        self.layout_effects.push(effect);
    }

    // -- foco ---------------------------------------------------------------

    pub fn handle_input_by_id_anywhere(
        &mut self,
        id: usize,
        data: &str,
        ctx: &InputContext,
    ) -> bool {
        if let Some(root) = &mut self.layout_root {
            if root.handle_input_by_id(id, data, ctx) {
                return true;
            }
        }
        for child in &mut self.children {
            if child.handle_input_by_id(id, data, ctx) {
                return true;
            }
        }
        for overlay in &mut self.overlays {
            if overlay.component.handle_input_by_id(id, data, ctx) {
                return true;
            }
        }
        false
    }

    pub fn scroll_by_id_anywhere(&mut self, id: usize, delta: i32) -> Option<i32> {
        if let Some(root) = &mut self.layout_root {
            if let Some(r) = root.scroll_by_id(id, delta) {
                return Some(r);
            }
        }
        for child in &mut self.children {
            if let Some(r) = child.scroll_by_id(id, delta) {
                return Some(r);
            }
        }
        for overlay in &mut self.overlays {
            if let Some(r) = overlay.component.scroll_by_id(id, delta) {
                return Some(r);
            }
        }
        None
    }

    pub fn scroll_to_top_by_id_anywhere(&mut self, id: usize) -> bool {
        for child in &mut self.children {
            if child.scroll_to_top_by_id(id) {
                return true;
            }
        }
        for overlay in &mut self.overlays {
            if overlay.component.scroll_to_top_by_id(id) {
                return true;
            }
        }
        false
    }

    pub fn scroll_to_end_by_id_anywhere(&mut self, id: usize) -> bool {
        if let Some(root) = &mut self.layout_root {
            if root.scroll_to_end_by_id(id) {
                return true;
            }
        }
        for child in &mut self.children {
            if child.scroll_to_end_by_id(id) {
                return true;
            }
        }
        for overlay in &mut self.overlays {
            if overlay.component.scroll_to_end_by_id(id) {
                return true;
            }
        }
        false
    }

    pub fn is_at_end_by_id_anywhere(&self, id: usize) -> bool {
        self.layout_root
            .as_ref()
            .is_none_or(|r| r.is_at_end_by_id(id))
            && self.children.iter().all(|c| c.is_at_end_by_id(id))
            && self
                .overlays
                .iter()
                .all(|o| o.component.is_at_end_by_id(id))
    }

    pub fn render_by_id_anywhere(&mut self, id: usize, width: usize) -> Option<Vec<String>> {
        if let Some(root) = &mut self.layout_root {
            if let Some(r) = root.render_by_id(id, width) {
                return Some(r);
            }
        }
        for child in &mut self.children {
            if let Some(r) = child.render_by_id(id, width) {
                return Some(r);
            }
        }
        for overlay in &mut self.overlays {
            if let Some(r) = overlay.component.render_by_id(id, width) {
                return Some(r);
            }
        }
        None
    }

    pub fn scroll_to_by_id_anywhere(
        &mut self,
        id: usize,
        top: usize,
        disable_follow: bool,
    ) -> bool {
        if let Some(root) = &mut self.layout_root {
            if root.scroll_to_by_id(id, top, disable_follow) {
                return true;
            }
        }
        for child in &mut self.children {
            if child.scroll_to_by_id(id, top, disable_follow) {
                return true;
            }
        }
        for overlay in &mut self.overlays {
            if overlay.component.scroll_to_by_id(id, top, disable_follow) {
                return true;
            }
        }
        false
    }

    pub fn is_following_end_by_id_anywhere(&self, id: usize) -> bool {
        self.layout_root
            .as_ref()
            .is_some_and(|r| r.is_following_end_by_id(id))
            || self.children.iter().any(|c| c.is_following_end_by_id(id))
            || self
                .overlays
                .iter()
                .any(|o| o.component.is_following_end_by_id(id))
    }

    pub fn set_scrollbar_active_by_id_anywhere(&mut self, id: usize, active: bool) -> bool {
        if let Some(root) = &mut self.layout_root {
            if root.set_scrollbar_active_by_id(id, active) {
                return true;
            }
        }
        for child in &mut self.children {
            if child.set_scrollbar_active_by_id(id, active) {
                return true;
            }
        }
        for overlay in &mut self.overlays {
            if overlay.component.set_scrollbar_active_by_id(id, active) {
                return true;
            }
        }
        false
    }

    /// Sincroniza flags compartilhadas para os campos do core.
    pub fn sync_render_flags(&mut self) {
        if let Some(force) = self.render_flags.take() {
            self.request_render(force);
        }
    }

    pub fn can_scroll_by_id_anywhere(&self, id: usize) -> bool {
        self.layout_root
            .as_ref()
            .is_some_and(|r| r.can_scroll_by_id(id))
            || self.children.iter().any(|c| c.can_scroll_by_id(id))
            || self
                .overlays
                .iter()
                .any(|o| o.component.can_scroll_by_id(id))
    }

    pub fn handle_mouse_by_id_anywhere(
        &mut self,
        id: usize,
        event: &TuiMouseEvent,
    ) -> Option<TuiMouseEventResult> {
        if let Some(root) = &mut self.layout_root {
            if let Some(r) = root.handle_mouse_by_id(id, event) {
                return Some(r);
            }
        }
        for child in &mut self.children {
            if let Some(r) = child.handle_mouse_by_id(id, event) {
                return Some(r);
            }
        }
        for overlay in &mut self.overlays {
            if let Some(r) = overlay.component.handle_mouse_by_id(id, event) {
                return Some(r);
            }
        }
        None
    }

    pub fn set_focus(&mut self, id: Option<usize>) {
        if self.focused_id == id {
            // Ainda assim garante a flag no componente.
            if let Some(fa) = id {
                self.set_focus_flag(fa, true);
            }
            return;
        }
        if let Some(old) = self.focused_id.take() {
            self.set_focus_flag(old, false);
        }
        self.content_changed = true;
        if let Some(new_id) = id {
            self.set_focus_flag(new_id, true);
        }
        self.focused_id = id;
    }

    fn set_focus_flag(&mut self, id: usize, focused: bool) {
        if let Some(root) = &mut self.layout_root {
            if root.set_focused_by_id(id, focused) {
                return;
            }
        }
        for child in &mut self.children {
            if child.set_focused_by_id(id, focused) {
                return;
            }
        }
        for overlay in &mut self.overlays {
            if overlay.component.set_focused_by_id(id, focused) {
                return;
            }
        }
    }

    pub fn get_focused_id(&self) -> Option<usize> {
        self.focused_id
    }

    /// O componente focado captura input de viewport? (search/pickers)
    pub fn focused_captures_viewport_input(&self) -> bool {
        match self.focused_id {
            Some(id) => {
                self.layout_root
                    .as_ref()
                    .is_some_and(|r| r.captures_viewport_by_id(id))
                    || self.children.iter().any(|c| c.captures_viewport_by_id(id))
                    || self
                        .overlays
                        .iter()
                        .any(|o| o.component.captures_viewport_by_id(id))
            }
            None => false,
        }
    }

    pub fn focused_wants_key_release(&self) -> bool {
        match self.focused_id {
            Some(id) => {
                self.layout_root
                    .as_ref()
                    .is_some_and(|r| r.wants_key_release_by_id(id))
                    || self.children.iter().any(|c| c.wants_key_release_by_id(id))
                    || self
                        .overlays
                        .iter()
                        .any(|o| o.component.wants_key_release_by_id(id))
            }
            None => false,
        }
    }

    pub fn invalidate_all(&mut self) {
        if let Some(root) = &mut self.layout_root {
            root.invalidate();
        }
        for child in &mut self.children {
            child.invalidate();
        }
        for overlay in &mut self.overlays {
            overlay.component.invalidate();
        }
    }

    // -- overlays -------------------------------------------------------------

    pub fn show_overlay(
        &mut self,
        component: Box<dyn Component>,
        options: OverlayOptions,
    ) -> usize {
        let id = component.id();
        self.overlay_focus_counter += 1;
        let entry = OverlayEntry {
            component,
            options,
            pre_focus: self.focused_id,
            hidden: false,
            focus_order: self.overlay_focus_counter,
            bounds: None,
            last_lines: Vec::new(),
            last_box: None,
        };
        self.overlays.push(entry);
        if !self.overlays.last().unwrap().options.non_capturing {
            self.set_focus(Some(id));
        }
        self.content_changed = true;
        id
    }

    pub fn hide_overlay(&mut self) {
        if let Some(entry) = self.overlays.pop() {
            let removed_id = entry.component.id();
            if self.focused_id == Some(removed_id) {
                let target = self.topmost_visible_capturing().or(entry.pre_focus);
                self.set_focus(target);
            }
            // Retargeta preFocus de outros overlays que apontavam para o removido.
            for other in &mut self.overlays {
                if other.pre_focus == Some(removed_id) {
                    other.pre_focus = entry.pre_focus;
                }
            }
            self.content_changed = true;
        }
    }

    pub fn has_overlay(&self) -> bool {
        self.overlays.iter().any(|o| !o.hidden)
    }

    fn topmost_visible_capturing(&self) -> Option<usize> {
        self.overlays
            .iter()
            .filter(|o| !o.hidden && !o.options.non_capturing)
            .max_by_key(|o| o.focus_order)
            .map(|o| o.component.id())
    }

    pub fn hide_overlay_by_id(&mut self, id: usize) {
        if let Some(pos) = self.overlays.iter().position(|o| o.component.id() == id) {
            let entry = self.overlays.remove(pos);
            if self.focused_id == Some(id) {
                let target = self.topmost_visible_capturing().or(entry.pre_focus);
                self.set_focus(target);
            }
            for other in &mut self.overlays {
                if other.pre_focus == Some(id) {
                    other.pre_focus = entry.pre_focus;
                }
            }
            self.content_changed = true;
        }
    }

    pub fn set_overlay_hidden(&mut self, id: usize, hidden: bool) {
        let pre_focus = match self.overlays.iter_mut().find(|o| o.component.id() == id) {
            Some(entry) => {
                entry.hidden = hidden;
                if hidden {
                    entry.pre_focus
                } else {
                    self.overlay_focus_counter += 1;
                    entry.focus_order = self.overlay_focus_counter;
                    None
                }
            }
            None => return,
        };
        if hidden {
            if self.focused_id == Some(id) {
                let target = self.topmost_visible_capturing().or(pre_focus);
                self.set_focus(target);
            }
        } else if !self
            .overlays
            .iter()
            .find(|o| o.component.id() == id)
            .is_none_or(|o| o.options.non_capturing)
        {
            self.set_focus(Some(id));
        }
        self.content_changed = true;
    }

    pub fn overlay_is_focused(&self, id: usize) -> bool {
        self.focused_id == Some(id)
    }

    pub fn focused_is_overlay(&self) -> bool {
        match self.focused_id {
            Some(id) => self.overlays.iter().any(|o| o.component.id() == id),
            None => false,
        }
    }

    pub fn resolve_overlay_layout(
        &self,
        options: &OverlayOptions,
        term_width: usize,
        term_height: usize,
        content_height: usize,
    ) -> OverlayBounds {
        let m = &options.margin;
        let avail_w = term_width.saturating_sub(m.left + m.right).max(1);
        let avail_h = term_height.saturating_sub(m.top + m.bottom).max(1);
        let mut width = options
            .width
            .as_ref()
            .map(|s| s.resolve(avail_w))
            .unwrap_or_else(|| 80.min(avail_w));
        if let Some(min_w) = options.min_width {
            width = width.max(min_w);
        }
        width = width.clamp(1, avail_w);
        let max_h = options
            .max_height
            .as_ref()
            .map(|s| s.resolve(term_height))
            .unwrap_or(usize::MAX);
        let height = content_height.min(max_h).max(1);
        let row = self.resolve_axis_pos(
            options.row.as_ref(),
            m.top,
            avail_h,
            height,
            term_height,
            options.offset_y,
            options.anchor,
            true,
        );
        let col = self.resolve_axis_pos(
            options.col.as_ref(),
            m.left,
            avail_w,
            width,
            term_width,
            options.offset_x,
            options.anchor,
            false,
        );
        OverlayBounds {
            row,
            col,
            width,
            height,
        }
    }

    #[allow(clippy::too_many_arguments)] // eixos escalares posicionais (2 chamadas)
    fn resolve_axis_pos(
        &self,
        explicit: Option<&SizeValue>,
        margin_start: usize,
        avail: usize,
        size: usize,
        _total: usize,
        offset: i32,
        anchor: OverlayAnchor,
        is_row: bool,
    ) -> usize {
        let base: i32 = match explicit {
            Some(SizeValue::Percent(p)) => {
                margin_start as i32
                    + (((avail.saturating_sub(size)) as f64 * p / 100.0).floor() as i32)
            }
            Some(SizeValue::Absolute(n)) => *n as i32,
            None => {
                let in_middle = matches!(
                    anchor,
                    OverlayAnchor::Center
                        | OverlayAnchor::TopCenter
                        | OverlayAnchor::BottomCenter
                        | OverlayAnchor::MiddleLeft
                        | OverlayAnchor::MiddleRight
                );
                let at_start = matches!(
                    anchor,
                    OverlayAnchor::TopLeft | OverlayAnchor::MiddleLeft | OverlayAnchor::BottomLeft
                );
                let at_end = matches!(
                    anchor,
                    OverlayAnchor::TopRight
                        | OverlayAnchor::MiddleRight
                        | OverlayAnchor::BottomRight
                );
                let _ = (in_middle, at_start, at_end);
                // Âncoras compostas: para linha, Top*=início, Bottom*=fim;
                // Middle*=meio. Para coluna, *Left=início, *Right=fim.
                if is_row {
                    match anchor {
                        OverlayAnchor::TopLeft
                        | OverlayAnchor::TopCenter
                        | OverlayAnchor::TopRight => margin_start as i32,
                        OverlayAnchor::BottomLeft
                        | OverlayAnchor::BottomCenter
                        | OverlayAnchor::BottomRight => {
                            margin_start as i32 + avail as i32 - size as i32
                        }
                        _ => margin_start as i32 + ((avail.saturating_sub(size)) / 2) as i32,
                    }
                } else {
                    match anchor {
                        OverlayAnchor::TopLeft
                        | OverlayAnchor::MiddleLeft
                        | OverlayAnchor::BottomLeft => margin_start as i32,
                        OverlayAnchor::TopRight
                        | OverlayAnchor::MiddleRight
                        | OverlayAnchor::BottomRight => {
                            margin_start as i32 + avail as i32 - size as i32
                        }
                        _ => margin_start as i32 + ((avail.saturating_sub(size)) / 2) as i32,
                    }
                }
            }
        };
        let with_offset = base + offset;
        with_offset
            .max(margin_start as i32)
            .min(margin_start as i32 + avail as i32 - size.min(avail) as i32)
            .max(0) as usize
    }

    // -- input pipeline -------------------------------------------------------

    /// Entrega input bruto ao componente focado (após listeners e consumo de
    /// respostas do terminal). Retorna true se algo foi entregue.
    pub fn deliver_to_focused(&mut self, data: &str) -> bool {
        let Some(id) = self.focused_id else {
            return false;
        };
        if super::keys::is_key_release(data) && !self.focused_wants_key_release() {
            return false;
        }
        let ctx = self.input_context();
        self.handle_input_by_id_anywhere(id, data, &ctx)
    }

    /// Pipeline de input da TuiBase (sem as etapas de terminal que vivem na
    /// tela): listeners → entrega ao focado.
    pub fn handle_terminal_input(&mut self, data: &str) -> bool {
        let mut current = data.to_string();
        for listener in self.listeners.clone() {
            match listener(&current) {
                InputListenerResult::Consume => return true,
                InputListenerResult::Rewrite(next) => current = next,
                InputListenerResult::Pass => {}
            }
        }

        self.deliver_to_focused(&current)
    }

    /// Tenta consumir uma resposta de cor do terminal (OSC 10/11/4, DA1).
    /// Retorna true se consumida.
    pub fn consume_terminal_color_response(&mut self, data: &str) -> bool {
        use super::terminal_colors::{parse_osc_color_response, OscColorTarget};
        if let Some((target, color)) = parse_osc_color_response(data) {
            if self.pending_color_queries.is_empty() {
                return false;
            }
            let idx = match target {
                OscColorTarget::Foreground => {
                    self.terminal_colors.foreground = Some(color);
                    Some(0usize)
                }
                OscColorTarget::Background => {
                    self.terminal_colors.background = Some(color);
                    Some(1usize)
                }
                OscColorTarget::Palette(n) => Some(2 + n as usize),
            };
            if let Some(query) = self.pending_color_queries.first_mut() {
                if let Some(i) = idx {
                    if i < query.replied.len() {
                        query.replied[i] = true;
                    }
                }
            }
            return true;
        }
        // DA1 sentinela: \x1b[<...c completa a query.
        if is_da1_response(data) && !self.pending_color_queries.is_empty() {
            self.complete_color_query();
            return true;
        }
        false
    }

    fn complete_color_query(&mut self) {
        if let Some(query) = self.pending_color_queries.first() {
            if query.replied.iter().skip(2).all(|r| *r) {
                // Paleta completa (16) — o preenchimento real vem de
                // consume_terminal_color_response acima.
            }
        }
        self.pending_color_queries.drain(..1);
    }

    pub fn register_color_query(&mut self) {
        self.pending_color_queries.push(ColorQueryState {
            replied: vec![false; 18],
        });
    }

    pub fn tick_children(&mut self, now: Instant) -> bool {
        let ctx = self.input_context();
        let mut dirty = false;
        if let Some(root) = &mut self.layout_root {
            dirty |= root.tick(now, &ctx);
        }
        for child in &mut self.children {
            dirty |= child.tick(now, &ctx);
        }
        for overlay in &mut self.overlays {
            if !overlay.hidden {
                dirty |= overlay.component.tick(now, &ctx);
            }
        }
        dirty
    }
}

pub fn is_da1_response(data: &str) -> bool {
    // ^\x1b\[\?[\d;]*c$
    let Some(body) = data.strip_prefix("\x1b[?") else {
        return false;
    };
    let Some(body) = body.strip_suffix('c') else {
        return false;
    };
    body.chars().all(|c| c.is_ascii_digit() || c == ';')
}

/// Re-export conveniente.
pub type SharedRefCell<T> = Rc<RefCell<T>>;

/// `Box<dyn Component>` delega tudo ao componente interno (identidade = inner).
impl Component for Box<dyn Component> {
    fn render(&mut self, width: usize) -> Vec<String> {
        (**self).render(width)
    }
    fn handle_input(&mut self, data: &str, ctx: &InputContext) {
        (**self).handle_input(data, ctx)
    }
    fn handle_mouse(&mut self, event: &TuiMouseEvent) -> Option<TuiMouseEventResult> {
        (**self).handle_mouse(event)
    }
    fn invalidate(&mut self) {
        (**self).invalidate()
    }
    fn is_focused(&self) -> bool {
        (**self).is_focused()
    }
    fn set_focused(&mut self, focused: bool) {
        (**self).set_focused(focused)
    }
    fn wants_key_release(&self) -> bool {
        (**self).wants_key_release()
    }
    fn captures_viewport_input(&self) -> bool {
        (**self).captures_viewport_input()
    }
    fn tick(&mut self, now: Instant, ctx: &InputContext) -> bool {
        (**self).tick(now, ctx)
    }
    fn intrinsic_height(&mut self, width: usize) -> usize {
        (**self).intrinsic_height(width)
    }
    fn paint_layout(
        &mut self,
        ctx: &mut super::layout::LayoutCtx,
        x: usize,
        y: usize,
        width: usize,
        height: usize,
    ) {
        (**self).paint_layout(ctx, x, y, width, height)
    }
    fn children_mut(&mut self) -> Vec<&mut dyn Component> {
        (**self).children_mut()
    }
    fn children_ref(&self) -> Vec<&dyn Component> {
        (**self).children_ref()
    }
    fn handle_input_by_id(&mut self, id: usize, data: &str, ctx: &InputContext) -> bool {
        (**self).handle_input_by_id(id, data, ctx)
    }
    fn is_focused_by_id(&self, id: usize) -> bool {
        (**self).is_focused_by_id(id)
    }
    fn wants_key_release_by_id(&self, id: usize) -> bool {
        (**self).wants_key_release_by_id(id)
    }
    fn captures_viewport_by_id(&self, id: usize) -> bool {
        (**self).captures_viewport_by_id(id)
    }
    fn handle_mouse_by_id(
        &mut self,
        id: usize,
        event: &TuiMouseEvent,
    ) -> Option<TuiMouseEventResult> {
        (**self).handle_mouse_by_id(id, event)
    }
    fn scroll_by_id(&mut self, id: usize, delta: i32) -> Option<i32> {
        (**self).scroll_by_id(id, delta)
    }
    fn scroll_to_top_by_id(&mut self, id: usize) -> bool {
        (**self).scroll_to_top_by_id(id)
    }
    fn scroll_to_end_by_id(&mut self, id: usize) -> bool {
        (**self).scroll_to_end_by_id(id)
    }
    fn is_at_end_by_id(&self, id: usize) -> bool {
        (**self).is_at_end_by_id(id)
    }
    fn can_scroll_by_id(&self, id: usize) -> bool {
        (**self).can_scroll_by_id(id)
    }
    fn render_by_id(&mut self, id: usize, width: usize) -> Option<Vec<String>> {
        (**self).render_by_id(id, width)
    }
    fn scroll_to_by_id(&mut self, id: usize, top: usize, disable_follow: bool) -> bool {
        (**self).scroll_to_by_id(id, top, disable_follow)
    }
    fn is_following_end_by_id(&self, id: usize) -> bool {
        (**self).is_following_end_by_id(id)
    }
    fn set_scrollbar_active_by_id(&mut self, id: usize, active: bool) -> bool {
        (**self).set_scrollbar_active_by_id(id, active)
    }
    fn set_focused_by_id(&mut self, id: usize, focused: bool) -> bool {
        (**self).set_focused_by_id(id, focused)
    }
    fn clear_all_focus(&mut self) {
        (**self).clear_all_focus()
    }
    fn scroll_by(&mut self, delta: i32) -> Option<i32> {
        (**self).scroll_by(delta)
    }
    fn scroll_to_top_of(&mut self) -> bool {
        (**self).scroll_to_top_of()
    }
    fn scroll_to_end_of(&mut self) -> bool {
        (**self).scroll_to_end_of()
    }
    fn is_at_end_of(&self) -> bool {
        (**self).is_at_end_of()
    }
    fn can_scroll_of(&self) -> bool {
        (**self).can_scroll_of()
    }
    fn id(&self) -> usize {
        (**self).id()
    }
}
