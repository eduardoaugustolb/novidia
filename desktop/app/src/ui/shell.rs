//! Frame de três colunas do harness: barra lateral, centro e painel direito.
//! A geometria segue o contrato original: a barra lateral nunca cede espaço,
//! o centro tem mínimo de 400px enquanto o painel direito reserva faixa e o
//! painel direito perde a faixa antes do centro encolher.
use gpui::prelude::*;
use gpui::{
    Animation, AnimationExt, Context, Div, MouseButton, MouseDownEvent, MouseMoveEvent,
    SharedString, Stateful, StatefulInteractiveElement, Window, deferred, div, px,
};

use crate::app::{DragKind, DragState, Playground, Section, drag_target_width};
use crate::theme::palette;
use crate::ui::frame::{self, Columns, SIDEBAR_COLLAPSED, SIDEBAR_DEFAULT};
use crate::ui::layout::{HEADER_H, PAGE_PAD_X, PAGE_PAD_Y};
use crate::ui::motion::{
    DURATION_EXIT, DURATION_FAST, DURATION_NORMAL, DURATION_SHEET, DURATION_TOAST, ease_drawer,
    ease_in_out_emil, ease_out_emil, shadow_sheet, shadow_toast,
};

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

/// Botão discreto no header para recolher/expandir a barra lateral (útil no trilho e no drawer).
pub fn sidebar_toggle_button(app: &Playground, cx: &mut Context<Playground>) -> Stateful<Div> {
    let palette = palette();
    let expanded = if app.layout.is_narrow() {
        app.layout.narrow_expanded
    } else {
        !app.layout.is_collapsed()
    };
    crate::ui::widgets::icon_tooltip(
        div()
            .id("shell-toggle-sidebar")
            .cursor_pointer()
            .flex()
            .items_center()
            .justify_center()
            .size(px(28.))
            .rounded(px(8.))
            .border_1()
            .border_color(palette.border_l2)
            .text_size(px(13.))
            .text_color(if expanded {
                palette.label_primary
            } else {
                palette.label_secondary
            })
            .hover(|style| style.bg(palette.interactive_bg_hover))
            .active(|style| style.bg(palette.interactive_bg_active))
            .on_click(cx.listener(|app, _event, _window, cx| {
                app.layout.toggle_sidebar();
                cx.notify();
            }))
            .child(crate::ui::icons::icon(
                crate::ui::icons::IconKind::SidebarToggle,
                14.,
                palette.label_secondary,
            )),
        "shell-toggle-sidebar",
        if expanded {
            "Recolher barra lateral"
        } else {
            "Expandir barra lateral"
        },
        cx,
    )
}

/// Cabeçalho dos painéis globais do centro.
pub fn header(
    app: &Playground,
    cx: &mut Context<Playground>,
    title: impl Into<SharedString>,
    subtitle: impl Into<SharedString>,
    actions: Div,
) -> Div {
    let title: SharedString = title.into();
    let subtitle: SharedString = subtitle.into();
    let palette = palette();
    let show_sidebar_btn = app.layout.is_collapsed() || app.layout.is_narrow();
    div()
        .flex()
        .flex_col()
        .justify_center()
        .min_h(px(HEADER_H + 16.))
        .gap(px(2.))
        .px(px(PAGE_PAD_X))
        .py(px(12.))
        .border_b_1()
        .border_color(palette.border_l1)
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap(px(12.))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(10.))
                        .min_w_0()
                        .when(show_sidebar_btn, |this| {
                            this.child(sidebar_toggle_button(app, cx))
                        })
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(2.))
                                .min_w_0()
                                .child(
                                    div()
                                        .truncate()
                                        .text_lg()
                                        .font_weight(gpui::FontWeight::SEMIBOLD)
                                        .text_color(palette.label_primary)
                                        .child(title),
                                )
                                .child(
                                    div()
                                        .truncate()
                                        .text_sm()
                                        .text_color(palette.label_caption)
                                        .child(subtitle),
                                ),
                        ),
                )
                .child(actions),
        )
}

/// Conteúdo do slot `main`: a conversa (padrão) ou um painel global,
/// com transição suave ao alternar entre seções.
pub fn main_slot(
    app: &Playground,
    window: &Window,
    cx: &mut Context<Playground>,
) -> gpui::AnyElement {
    let section_key = app.section as usize;
    let inner = match app.section {
        Section::Conversation => div()
            .flex_1()
            .min_w_0()
            .h_full()
            .child(crate::ui::conversation::conversation(app, window, cx)),
        Section::Proxy => div()
            .flex_1()
            .min_w_0()
            .h_full()
            .child(crate::ui::views::proxy_panel(app, cx)),
        Section::Settings => div()
            .flex_1()
            .min_w_0()
            .h_full()
            .child(crate::ui::settings::settings(app, cx)),
        Section::Automation => {
            let actions = div().flex().items_center().gap(px(8.)).child(
                crate::ui::widgets::button(
                    if app.schedule_form_open {
                        "Fechar formulário"
                    } else {
                        "+ Agendar tarefa"
                    },
                    !app.schedule_form_open,
                    cx.listener(|app, _event, window, cx| {
                        app.schedule_form_open = !app.schedule_form_open;
                        app.schedule_form_error = None;
                        if app.schedule_form_open {
                            app.schedule_prompt_focus.focus(window);
                        }
                        cx.notify();
                    }),
                ),
            );
            div()
                .flex()
                .flex_col()
                .size_full()
                .min_w_0()
                .child(header(
                    app,
                    cx,
                    app.section.label(),
                    app.section.note(),
                    actions,
                ))
                .child(
                    div()
                        .id("main-slot-scroll")
                        .flex_1()
                        .min_h_0()
                        .overflow_y_scroll()
                        .px(px(PAGE_PAD_X))
                        .py(px(PAGE_PAD_Y))
                        .child(crate::ui::schedule::render(app, window, cx)),
                )
        }
        Section::Plugins => {
            let actions = div()
                .flex()
                .items_center()
                .gap(px(8.))
                .child(crate::ui::widgets::button(
                    "Importar pasta…",
                    false,
                    cx.listener(|app, _event, _window, cx| {
                        app.import_skill_folder(cx);
                    }),
                ))
                .child(crate::ui::widgets::button(
                    if app.skill_form_open {
                        "Fechar"
                    } else {
                        "+ Nova skill"
                    },
                    !app.skill_form_open,
                    cx.listener(|app, _event, window, cx| {
                        app.skill_form_open = !app.skill_form_open;
                        app.skill_form_error = None;
                        if app.skill_form_open {
                            app.skill_name_focus.focus(window);
                        }
                        cx.notify();
                    }),
                ));
            div()
                .flex()
                .flex_col()
                .size_full()
                .min_w_0()
                .child(header(
                    app,
                    cx,
                    app.section.label(),
                    app.section.note(),
                    actions,
                ))
                .child(
                    div()
                        .flex_1()
                        .min_h_0()
                        .child(crate::ui::views::plugins_panel(app, window, cx)),
                )
        }
    };

    inner
        .with_animation(
            ("main-slot-enter", section_key),
            Animation::new(DURATION_NORMAL).with_easing(ease_out_emil),
            |element, delta| element.opacity(delta),
        )
        .into_any_element()
}

/// Handle de resize entre duas colunas.
///
/// Apenas inicia o arrasto no `mouse_down` (ou reseta para a largura padrão no
/// duplo clique). O rastreamento e o encerramento vivem no frame raiz para que
/// soltar o mouse fora da faixa de 8px ou fora da janela sempre encerre o gesto.
fn drag_handle(app: &Playground, cx: &mut Context<Playground>, side: DragKind) -> Stateful<Div> {
    let palette = palette();
    let dragging_this = app.drag.is_some_and(|drag| drag.kind == side);
    let cols = columns(app);
    let initial_width = match side {
        DragKind::Sidebar => cols.sidebar,
        DragKind::Rightbar => cols.rightbar,
    };
    let group_name: SharedString = match side {
        DragKind::Sidebar => "drag-handle-sidebar".into(),
        DragKind::Rightbar => "drag-handle-rightbar".into(),
    };
    let id: SharedString = match side {
        DragKind::Sidebar => "shell-handle-sidebar".into(),
        DragKind::Rightbar => "shell-handle-rightbar".into(),
    };

    div()
        .id(id)
        .group(group_name.clone())
        .flex()
        .items_center()
        .justify_center()
        .w(px(HANDLE_WIDTH))
        .h_full()
        .flex_none()
        .cursor_col_resize()
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(move |app, event: &MouseDownEvent, _window, cx| {
                cx.stop_propagation();
                if event.click_count == 2 {
                    app.drag = None;
                    match side {
                        DragKind::Sidebar => app.layout.set_sidebar(SIDEBAR_DEFAULT),
                        DragKind::Rightbar => app
                            .layout
                            .set_rightbar(frame::rightbar_default_width(app.layout.viewport_width)),
                    }
                    cx.notify();
                    return;
                }
                app.drag = Some(DragState {
                    kind: side,
                    start_x: event.position.x,
                    start_width: initial_width,
                });
                cx.notify();
            }),
        )
        .child(
            div()
                .w(px(if dragging_this { 3. } else { 1. }))
                .h(px(if dragging_this { 56. } else { 28. }))
                .rounded_full()
                .bg(if dragging_this {
                    palette.state_business_primary
                } else {
                    palette.border_l2
                })
                .group_hover(group_name, |style| {
                    style
                        .w(px(3.))
                        .h(px(44.))
                        .bg(palette.state_business_primary)
                }),
        )
}

/// Coluna do painel direito, ancorada à borda direita do frame com abertura deslizante.
fn rightbar_column(
    app: &Playground,
    window: &Window,
    cx: &mut Context<Playground>,
    width: f32,
) -> gpui::AnyElement {
    if width <= 0.0 || !app.layout.rightbar_shown {
        return div().w(px(0.)).flex_none().into_any_element();
    }
    let palette = palette();
    div()
        .w(px(width))
        .flex_none()
        .h_full()
        .overflow_hidden()
        .border_l_1()
        .border_color(palette.border_l2)
        .bg(palette.bg_base)
        .child(crate::ui::rightbar::rightbar(app, window, cx))
        .with_animation(
            "rightbar-column-enter",
            Animation::new(DURATION_SHEET).with_easing(ease_drawer),
            move |element, delta| {
                element
                    .w(px(width * (0.25 + 0.75 * delta)))
                    .opacity(0.2 + 0.8 * delta)
            },
        )
        .into_any_element()
}

/// Drawer sobreposto para a sidebar quando a janela é estreita e o usuário abriu o menu.
fn sidebar_drawer_overlay(
    app: &Playground,
    window: &Window,
    cx: &mut Context<Playground>,
) -> gpui::AnyElement {
    let palette = palette();
    let drawer_width = (app.layout.viewport_width - 48.0).clamp(240.0, 296.0);
    deferred(
        div()
            .id("shell-sidebar-drawer-backdrop")
            .absolute()
            .inset_0()
            .flex()
            .bg(palette.scrim)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|app, _event, _window, cx| {
                    app.layout.narrow_expanded = false;
                    cx.notify();
                }),
            )
            .child(
                div()
                    .id("shell-sidebar-drawer-panel")
                    .w(px(drawer_width))
                    .h_full()
                    .occlude()
                    .border_r_1()
                    .border_color(palette.border_l2)
                    .shadow(shadow_sheet())
                    .on_mouse_down(MouseButton::Left, |_event, _window, cx| {
                        cx.stop_propagation();
                    })
                    .child(crate::ui::sidebar::sidebar(app, window, cx))
                    .with_animation(
                        "shell-sidebar-drawer-enter",
                        Animation::new(DURATION_SHEET).with_easing(ease_drawer),
                        move |element, delta| {
                            let offset = -drawer_width * (1.0 - delta);
                            element.ml(px(offset)).opacity(0.4 + 0.6 * delta)
                        },
                    ),
            )
            .into_any_element(),
    )
    .into_any_element()
}

/// Sheet flutuante à direita para o painel direito em telas estreitas.
fn rightbar_sheet_overlay(
    app: &Playground,
    window: &Window,
    cx: &mut Context<Playground>,
) -> gpui::AnyElement {
    let palette = palette();
    let sheet_width = (app.layout.viewport_width - 36.0).clamp(280.0, 440.0);
    deferred(
        div()
            .id("shell-rightbar-sheet-backdrop")
            .absolute()
            .inset_0()
            .flex()
            .justify_end()
            .bg(palette.scrim)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|app, _event, _window, cx| {
                    app.layout.close_rightbar();
                    cx.notify();
                }),
            )
            .child(
                div()
                    .id("shell-rightbar-sheet-panel")
                    .w(px(sheet_width))
                    .h_full()
                    .occlude()
                    .border_l_1()
                    .border_color(palette.border_l2)
                    .bg(palette.bg_base)
                    .shadow(shadow_sheet())
                    .on_mouse_down(MouseButton::Left, |_event, _window, cx| {
                        cx.stop_propagation();
                    })
                    .child(crate::ui::rightbar::rightbar(app, window, cx))
                    .with_animation(
                        "shell-rightbar-sheet-enter",
                        Animation::new(DURATION_SHEET).with_easing(ease_drawer),
                        move |element, delta| {
                            let offset = -sheet_width * (1.0 - delta);
                            element.mr(px(offset)).opacity(0.4 + 0.6 * delta)
                        },
                    ),
            )
            .into_any_element(),
    )
    .into_any_element()
}

/// Pílula flutuante de notificação (toast) no topo da janela.
fn toast_overlay(app: &Playground, cx: &mut Context<Playground>) -> Option<gpui::AnyElement> {
    let message = app.message.as_ref()?.clone();
    let palette = palette();
    let (dot_color, border_color) = match app.toast_kind {
        crate::app::ToastKind::Error => (palette.state_error, palette.state_error_wash),
        crate::app::ToastKind::Success => (palette.state_success, palette.border_l2),
        crate::app::ToastKind::Info => (palette.label_caption, palette.border_l2),
    };

    let pill = div()
        .id("shell-toast-pill")
        .flex()
        .items_center()
        .gap(px(10.))
        .max_w(px(480.))
        .px(px(14.))
        .py(px(9.))
        .rounded(px(14.))
        .bg(palette.surface_floating)
        .border_1()
        .border_color(border_color)
        .shadow(shadow_toast())
        .occlude()
        .child(div().size(px(7.)).rounded_full().flex_none().bg(dot_color))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .text_xs()
                .font_weight(gpui::FontWeight::MEDIUM)
                .text_color(palette.label_primary)
                .when(app.toast_kind == crate::app::ToastKind::Error, |text| {
                    text.child(div().text_color(palette.state_error).child("Erro"))
                })
                .child(message),
        )
        .child(
            crate::ui::widgets::icon_tooltip(
                div()
                    .id("shell-toast-close")
                    .cursor_pointer()
                    .flex()
                    .items_center()
                    .justify_center()
                    .size(px(20.))
                    .rounded_full()
                    .text_xs()
                    .text_color(palette.label_caption)
                    .hover(|style| {
                        style
                            .bg(palette.interactive_bg_hover)
                            .text_color(palette.label_primary)
                    })
                    .active(|style| style.bg(palette.interactive_bg_active))
                    .on_click(cx.listener(|app, _event, _window, cx| {
                        app.dismiss_toast(cx);
                    }))
                    .child("×"),
                "shell-toast-close",
                "Dispensar notificação",
                cx,
            ),
        );

    let animated_pill = if app.reduced_motion {
        pill.into_any_element()
    } else if app.toast_closing {
        pill.with_animation(
            ("shell-toast-exit", app.toast_id),
            Animation::new(DURATION_EXIT).with_easing(ease_in_out_emil),
            |element, delta| element.mt(px(-10.0 * delta)).opacity(1.0 - delta),
        )
        .into_any_element()
    } else {
        pill.with_animation(
            ("shell-toast-enter", app.toast_id),
            Animation::new(DURATION_TOAST).with_easing(ease_out_emil),
            |element, delta| element.mt(px(-10.0 * (1.0 - delta))).opacity(delta),
        )
        .into_any_element()
    };

    Some(
        deferred(
            div()
                .id("shell-toast-layer")
                .absolute()
                .top(px(14.))
                .left_0()
                .right_0()
                .flex()
                .justify_center()
                .px(px(16.))
                .child(animated_pill)
                .into_any_element(),
        )
        .into_any_element(),
    )
}

/// Frame completo: sidebar (ou trilho / drawer), centro, painel direito e toasts.
pub fn frame(app: &Playground, window: &Window, cx: &mut Context<Playground>) -> Div {
    let cols = columns(app);
    let palette = palette();
    let is_narrow = app.layout.is_narrow();
    let is_drawer = app.layout.is_drawer();
    let is_collapsed = app.layout.is_collapsed();
    let drawer_open = is_narrow && app.layout.narrow_expanded;
    let rightbar_fullscreen = app.layout.rightbar_shown && app.layout.rightbar_fullscreen;
    let rightbar_sheet =
        app.layout.rightbar_shown && !app.layout.rightbar_fullscreen && cols.rightbar == 0.0;

    let mut root = div()
        .relative()
        .flex()
        .size_full()
        .bg(palette.bg_base)
        .text_color(palette.label_primary)
        .on_mouse_move(cx.listener(|app, event: &MouseMoveEvent, _window, cx| {
            let Some(drag) = app.drag else {
                return;
            };
            // Guarda contra perda do mouse_up (por exemplo, solto fora da janela):
            // se o botão esquerdo não está mais pressionado, encerra o arrasto imediatamente.
            if !event.dragging() {
                app.drag = None;
                cx.notify();
                return;
            }
            let target = drag_target_width(drag, event.position.x);
            match drag.kind {
                DragKind::Sidebar => app.layout.set_sidebar(target),
                DragKind::Rightbar => app.layout.set_rightbar(target),
            }
            cx.notify();
        }))
        .on_mouse_up(
            MouseButton::Left,
            cx.listener(|app, _event, _window, cx| {
                if app.drag.take().is_some() {
                    cx.notify();
                }
            }),
        )
        .on_mouse_up_out(
            MouseButton::Left,
            cx.listener(|app, _event, _window, cx| {
                if app.drag.take().is_some() {
                    cx.notify();
                }
            }),
        );

    // Coluna fixa da barra lateral: trilho de ícones (56px) quando recolhida em
    // janelas >= 768px, coluna normal quando aberta em janelas >= 1024px, ou
    // oculta (< 768px) abrindo via drawer sobreposto.
    if !is_narrow && !is_collapsed {
        root = root
            .child(
                div()
                    .w(px(cols.sidebar))
                    .flex_none()
                    .h_full()
                    .child(crate::ui::sidebar::sidebar(app, window, cx))
                    .with_animation(
                        "shell-sidebar-enter",
                        Animation::new(DURATION_FAST).with_easing(ease_out_emil),
                        |element, delta| element.opacity(0.35 + 0.65 * delta),
                    ),
            )
            .child(drag_handle(app, cx, DragKind::Sidebar));
    } else if !is_drawer {
        root = root.child(
            div()
                .w(px(SIDEBAR_COLLAPSED))
                .flex_none()
                .h_full()
                .child(crate::ui::sidebar::sidebar_rail(app, cx))
                .with_animation(
                    "shell-sidebar-rail-enter",
                    Animation::new(DURATION_FAST).with_easing(ease_out_emil),
                    |element, delta| element.opacity(0.35 + 0.65 * delta),
                ),
        );
    }

    if rightbar_fullscreen {
        root = root.child(
            div()
                .flex_1()
                .min_w_0()
                .h_full()
                .bg(palette.bg_base)
                .child(crate::ui::rightbar::rightbar(app, window, cx)),
        );
    } else {
        root = root.child(
            div()
                .flex_1()
                .min_w_0()
                .h_full()
                .child(main_slot(app, window, cx)),
        );
        if cols.rightbar > 0.0 && app.layout.rightbar_shown {
            root = root.child(drag_handle(app, cx, DragKind::Rightbar));
            root = root.child(rightbar_column(app, window, cx, cols.rightbar));
        }
    }

    if drawer_open {
        root = root.child(sidebar_drawer_overlay(app, window, cx));
    }
    if rightbar_sheet {
        root = root.child(rightbar_sheet_overlay(app, window, cx));
    }
    if let Some(shortcuts) = crate::ui::shortcuts::dialog(app, window, cx) {
        root = root.child(shortcuts);
    }
    if let Some(projects) = crate::ui::projects::dialog(app, window, cx) {
        root = root.child(projects);
    }
    if let Some(onboarding) = crate::ui::onboarding::dialog(app, window, cx) {
        root = root.child(onboarding);
    }
    root = root.child(crate::ui::sidebar::session_context_menu(app, cx));
    if let Some(toast) = toast_overlay(app, cx) {
        root = root.child(toast);
    }

    if let Some((_, label, Some(position))) = app.tooltip.as_ref() {
        let p = crate::theme::palette();
        let size = window.viewport_size();
        root = root.child(
            deferred(
                div()
                    .absolute()
                    .left(position.x.min((size.width - px(200.)).max(px(6.))))
                    .top(if position.y + px(50.) > size.height {
                        (position.y - px(34.)).max(px(0.))
                    } else {
                        position.y + px(18.)
                    })
                    .max_w(px(200.))
                    .px(px(8.))
                    .py(px(5.))
                    .rounded(px(6.))
                    .border_1()
                    .border_color(p.border_l2)
                    .bg(p.surface_floating)
                    .text_xs()
                    .text_color(p.label_primary)
                    .child(*label),
            )
            .with_priority(3),
        );
    }

    root
}
