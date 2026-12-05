//! Frame de três colunas do harness: barra lateral, centro e painel direito.
//! A geometria segue o contrato original: a barra lateral nunca cede espaço,
//! o centro tem mínimo de 400px enquanto o painel direito reserva faixa e o
//! painel direito perde a faixa antes do centro encolher.
use gpui::prelude::*;
use gpui::{Context, MouseButton, MouseMoveEvent, div, px};

use crate::app::{Playground, Section};
use crate::theme::{color, solid};
use crate::ui::frame::{self, Columns};

/// Largura da faixa sensível ao arrasto das colunas.
const HANDLE_WIDTH: f32 = 8.0;

/// Colunas resolvidas para o estado atual do layout.
pub fn columns(app: &Playground) -> Columns {
    let viewport = app.layout.viewport_width;
    let sidebar = app.layout.sidebar_preference();
    let rightbar = app.layout.rightbar_track_width();
    frame::compute_columns(
        viewport,
        sidebar,
        rightbar,
        app.layout.collapsed_width(),
        false,
    )
}

/// Cabeçalho dos painéis globais do centro.
pub fn header(
    app: &Playground,
    title: impl Into<gpui::SharedString>,
    subtitle: impl Into<gpui::SharedString>,
    actions: gpui::Div,
) -> gpui::Div {
    div()
        .flex()
        .flex_col()
        .gap(px(2.))
        .px(px(20.))
        .pt(px(16.))
        .pb(px(10.))
        .border_b_1()
        .border_color(solid(color::LINE))
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap(px(12.))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(2.))
                        .child(
                            div()
                                .text_lg()
                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                .text_color(solid(color::INK))
                                .child(title),
                        )
                        .child(
                            div()
                                .text_sm()
                                .text_color(solid(color::MUTED))
                                .child(subtitle),
                        ),
                )
                .child(actions),
        )
}

/// Conteúdo do slot `main`: a conversa ou um painel global.
pub fn main_slot(app: &Playground, cx: &mut Context<Playground>) -> gpui::Div {
    if app.section == Section::Conversation {
        return crate::ui::conversation::conversation(app, cx);
    }
    let actions = div().flex().items_center().gap(px(8.));
    div()
        .flex()
        .flex_col()
        .size_full()
        .min_w_0()
        .child(header(
            app,
            app.section.label(),
            app.section.note(),
            actions,
        ))
        .child(
            div()
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .px(px(20.))
                .pb(px(24.))
                .child(crate::ui::views::render(app, cx)),
        )
}

/// Handle de resize entre duas colunas.
fn drag_handle(
    app: &Playground,
    cx: &mut Context<Playground>,
    side: crate::app::DragKind,
) -> gpui::Div {
    div()
        .w(px(HANDLE_WIDTH))
        .h_full()
        .flex_none()
        .cursor_col_resize()
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(move |app, event, _window, cx| {
                app.drag = Some(crate::app::DragState {
                    kind: side,
                    last_x: event.position.x,
                });
                cx.notify();
            }),
        )
        .on_mouse_move(cx.listener(move |app, event: &MouseMoveEvent, _window, cx| {
            let Some(drag) = app.drag.as_mut() else {
                return;
            };
            let x = event.position.x;
            let dx = (x - drag.last_x) as f32;
            drag.last_x = x;
            match drag.kind {
                crate::app::DragKind::Sidebar => {
                    let base = app.layout.sidebar;
                    app.layout.set_sidebar(base + dx);
                }
                crate::app::DragKind::Rightbar => {
                    let base = app.layout.rightbar_width();
                    app.layout.set_rightbar(base - dx);
                }
            }
            cx.notify();
        }))
        .on_mouse_up(
            MouseButton::Left,
            cx.listener(|app, _event, _window, cx| {
                app.drag = None;
                cx.notify();
            }),
        )
}

/// Coluna do painel direito, ancorada à borda direita do frame.
fn rightbar_column(app: &Playground, cx: &mut Context<Playground>, width: f32) -> gpui::Div {
    if width <= 0.0 || !app.layout.rightbar_shown {
        return div().w(px(0.)).flex_none();
    }
    div()
        .w(px(width))
        .flex_none()
        .h_full()
        .border_l_1()
        .border_color(solid(color::LINE))
        .bg(solid(color::RAIL))
        .child(crate::ui::rightbar::rightbar(app, cx))
}

/// Frame completo: sidebar, centro e painel direito.
pub fn frame(app: &Playground, cx: &mut Context<Playground>) -> gpui::Div {
    let cols = columns(app);
    let mut root = div()
        .flex()
        .size_full()
        .bg(solid(color::CANVAS))
        .text_color(solid(color::INK))
        .on_mouse_move(cx.listener(|app, event: &MouseMoveEvent, _window, cx| {
            let Some(drag) = app.drag.as_mut() else {
                return;
            };
            let x = event.position.x;
            let dx = (x - drag.last_x) as f32;
            drag.last_x = x;
            match drag.kind {
                crate::app::DragKind::Sidebar => {
                    let base = app.layout.sidebar;
                    app.layout.set_sidebar(base + dx);
                }
                crate::app::DragKind::Rightbar => {
                    let base = app.layout.rightbar_width();
                    app.layout.set_rightbar(base - dx);
                }
            }
            cx.notify();
        }))
        .child(
            div()
                .w(px(cols.sidebar))
                .flex_none()
                .h_full()
                .child(crate::ui::sidebar::sidebar(app, cx)),
        );

    if !app.layout.is_collapsed() && !app.layout.is_drawer() {
        root = root.child(drag_handle(app, cx, crate::app::DragKind::Sidebar));
    }

    root = root.child(
        div()
            .flex_1()
            .min_w_0()
            .h_full()
            .child(main_slot(app, cx)),
    );

    if cols.rightbar > 0.0 && app.layout.rightbar_shown {
        root = root.child(drag_handle(app, cx, crate::app::DragKind::Rightbar));
        root = root.child(rightbar_column(app, cx, cols.rightbar));
    }

    root
}
