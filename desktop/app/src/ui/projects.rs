//! Diálogo modal de gerenciamento e seleção de projetos (`workdir`) do app portátil.

use std::path::PathBuf;

use gpui::prelude::*;
use gpui::{
    Animation, AnimationExt, Context, Deferred, Div, FontWeight, MouseButton, SharedString,
    StatefulInteractiveElement, Window, deferred, div, px,
};

use crate::app::Playground;
use crate::projects::format_workspace_path;
use crate::theme::{alpha_of, palette, radius};
use crate::ui::icons::{self, IconKind};
use crate::ui::motion::{
    DURATION_EXIT, DURATION_NORMAL, DURATION_SHEET, ease_drawer, ease_in_out_emil, ease_out_emil,
    shadow_sheet,
};

/// Renderiza o diálogo modal de projetos quando `app.projects_open` está ativo.
pub fn dialog(app: &Playground, window: &Window, cx: &mut Context<Playground>) -> Option<Deferred> {
    if !app.projects_open {
        return None;
    }

    let p = palette();
    let focus = app.projects_input_focus.clone();
    let is_focused = focus.is_focused(window);
    let active_id = app.projects.active_project_id.clone();

    let path_input = div()
        .id("projects-path-input")
        .flex()
        .items_center()
        .gap(px(8.))
        .flex_1()
        .min_w_0()
        .h(px(36.))
        .px(px(12.))
        .rounded(px(radius::MD))
        .bg(p.bg_layer_1)
        .border_1()
        .border_color(if is_focused {
            p.state_business_primary
        } else {
            p.border_l3
        })
        .text_sm()
        .text_color(if app.projects_path_input.is_empty() {
            p.label_caption
        } else {
            p.label_primary
        })
        .cursor_text()
        .track_focus(&focus)
        .on_click(cx.listener(|app, _event, window, _cx| {
            app.projects_input_focus.focus(window);
        }))
        .on_key_down(cx.listener(|app, event: &gpui::KeyDownEvent, _window, cx| {
            match event.keystroke.key.as_str() {
                "backspace" => {
                    app.projects_path_input.pop();
                    app.projects_error = None;
                    cx.stop_propagation();
                    cx.notify();
                }
                "enter" | "return" => {
                    let raw = app.projects_path_input.trim().to_string();
                    if !raw.is_empty() {
                        app.switch_project(PathBuf::from(raw), cx);
                    }
                    cx.stop_propagation();
                }
                "escape" => {
                    app.close_projects_dialog(cx);
                    cx.stop_propagation();
                }
                _ => {
                    if let Some(ch) = crate::ui::composer::key_to_char(event) {
                        app.projects_path_input.push(ch);
                        app.projects_error = None;
                        cx.stop_propagation();
                        cx.notify();
                    }
                }
            }
        }))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .child(if app.projects_path_input.is_empty() {
                    "Digite o caminho da pasta (ex.: ~/projetos/meu-app)…".to_string()
                } else {
                    app.projects_path_input.clone()
                }),
        );

    let browse_button = div()
        .id("projects-browse-btn")
        .cursor_pointer()
        .tab_index(0)
        .flex()
        .items_center()
        .gap(px(6.))
        .h(px(36.))
        .px(px(12.))
        .rounded(px(radius::MD))
        .bg(p.bg_layer_2)
        .border_1()
        .border_color(p.border_l3)
        .text_sm()
        .text_color(p.label_primary)
        .hover(|style| style.bg(palette().interactive_bg_hover))
        .active(|style| style.bg(palette().interactive_bg_active))
        .on_click(cx.listener(|app, _event, _window, cx| {
            app.browse_project_directory(cx);
        }))
        .child(icons::icon(IconKind::Folder, 14., p.brand_primary))
        .child("Escolher…");

    let open_button = div()
        .id("projects-open-btn")
        .cursor_pointer()
        .tab_index(0)
        .flex()
        .items_center()
        .justify_center()
        .h(px(36.))
        .px(px(14.))
        .rounded(px(radius::MD))
        .bg(p.brand_primary)
        .text_sm()
        .font_weight(FontWeight::MEDIUM)
        .text_color(p.surface_floating)
        .hover(|style| style.opacity(0.9))
        .on_click(cx.listener(|app, _event, _window, cx| {
            let raw = app.projects_path_input.trim().to_string();
            if !raw.is_empty() {
                app.switch_project(PathBuf::from(raw), cx);
            }
        }))
        .child("Abrir");

    let list_body: Div = if app.projects.projects.is_empty() {
        div()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .py(px(32.))
            .gap(px(6.))
            .text_sm()
            .text_color(p.label_caption)
            .child("Nenhum projeto salvo ainda.")
            .child("Selecione uma pasta acima para definir o workdir.")
    } else {
        let mut container = div().flex().flex_col().gap(px(4.));
        for project in &app.projects.projects {
            let is_active = active_id.as_deref() == Some(project.id.as_str());
            let proj_path = project.path.clone();
            let proj_id = project.id.clone();
            let row_id = SharedString::from(format!("project-row-{}", project.id));
            let rm_id = SharedString::from(format!("project-rm-{}", project.id));

            container = container.child(
                div()
                    .id(row_id)
                    .cursor_pointer()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(10.))
                    .px(px(12.))
                    .py(px(9.))
                    .rounded(px(radius::MD))
                    .bg(if is_active {
                        alpha_of(p.brand_primary, 0.12)
                    } else {
                        p.bg_layer_1
                    })
                    .border_1()
                    .border_color(if is_active {
                        p.brand_primary
                    } else {
                        p.border_l2
                    })
                    .hover(|style| style.bg(palette().interactive_bg_hover))
                    .on_click(cx.listener(move |app, _event, _window, cx| {
                        app.switch_project(proj_path.clone(), cx);
                    }))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(10.))
                            .min_w_0()
                            .flex_1()
                            .child(icons::icon(
                                IconKind::Folder,
                                15.,
                                if is_active {
                                    p.brand_primary
                                } else {
                                    p.label_secondary
                                },
                            ))
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .min_w_0()
                                    .flex_1()
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(px(8.))
                                            .child(
                                                div()
                                                    .truncate()
                                                    .text_sm()
                                                    .font_weight(FontWeight::MEDIUM)
                                                    .text_color(p.label_primary)
                                                    .child(project.name.clone()),
                                            )
                                            .when(is_active, |el| {
                                                el.child(
                                                    div()
                                                        .px(px(6.))
                                                        .py(px(1.))
                                                        .rounded(px(radius::SM))
                                                        .bg(alpha_of(p.brand_primary, 0.2))
                                                        .text_xs()
                                                        .text_color(p.brand_primary)
                                                        .child("Ativo"),
                                                )
                                            }),
                                    )
                                    .child(
                                        div()
                                            .truncate()
                                            .text_xs()
                                            .text_color(p.label_caption)
                                            .child(format_workspace_path(&project.path)),
                                    ),
                            ),
                    )
                    .child(
                        div()
                            .id(rm_id)
                            .cursor_pointer()
                            .px(px(6.))
                            .py(px(2.))
                            .rounded(px(radius::SM))
                            .text_sm()
                            .text_color(p.label_caption)
                            .hover(|style| {
                                style
                                    .bg(palette().interactive_bg_hover)
                                    .text_color(palette().state_error)
                            })
                            .on_click(cx.listener(move |app, _event, _window, cx| {
                                cx.stop_propagation();
                                app.remove_project(&proj_id, cx);
                            }))
                            .child("×"),
                    ),
            );
        }
        container
    };

    let closing = app.projects_closing;
    let panel_base = div()
        .id("projects-dialog-panel")
        .w(px(560.))
        .max_h(px(580.))
        .flex()
        .flex_col()
        .rounded(px(radius::XL))
        .bg(p.surface_floating)
        .border_1()
        .border_color(p.border_l3)
        .shadow(shadow_sheet())
        .occlude()
        .on_mouse_down(MouseButton::Left, |_event, _window, cx| {
            cx.stop_propagation();
        })
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .px(px(18.))
                .py(px(14.))
                .border_b_1()
                .border_color(p.border_l2)
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(2.))
                        .child(
                            div()
                                .text_base()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(p.label_primary)
                                .child("Projetos e Workdir"),
                        )
                        .child(
                            div()
                                .text_xs()
                                .text_color(p.label_caption)
                                .child(format!(
                                    "Ativo: {}",
                                    app.active_workspace_display()
                                )),
                        ),
                )
                .child(
                    crate::ui::widgets::icon_tooltip(
                        div()
                            .id("projects-close-btn")
                            .cursor_pointer()
                            .px(px(8.))
                            .py(px(4.))
                            .rounded(px(radius::SM))
                            .text_sm()
                            .text_color(p.label_secondary)
                            .hover(|style| style.bg(palette().interactive_bg_hover))
                            .on_click(cx.listener(|app, _event, _window, cx| {
                                app.close_projects_dialog(cx);
                            }))
                            .child("✕"),
                        "projects-close-btn",
                        "Fechar projetos",
                        cx,
                    ),
                ),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(10.))
                .p(px(16.))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .child(path_input)
                        .child(browse_button)
                        .child(open_button),
                )
                .when_some(app.projects_error.clone(), |el, err| {
                    el.child(
                        div()
                            .px(px(10.))
                            .py(px(6.))
                            .rounded(px(radius::SM))
                            .bg(alpha_of(p.state_error, 0.14))
                            .text_xs()
                            .text_color(p.state_error)
                            .child(err),
                    )
                })
                .child(
                    div()
                        .id("projects-scroll-list")
                        .max_h(px(340.))
                        .overflow_y_scroll()
                        .child(list_body),
                ),
        );

    let panel = if closing {
        panel_base
            .with_animation(
                "projects-panel-exit",
                Animation::new(DURATION_EXIT).with_easing(ease_in_out_emil),
                |el, delta| el.mt(px(12.0 * delta)).opacity(1.0 - delta),
            )
            .into_any_element()
    } else {
        panel_base
            .with_animation(
                "projects-panel-enter",
                Animation::new(DURATION_SHEET).with_easing(ease_drawer),
                |el, delta| el.mt(px(16.0 * (1.0 - delta))).opacity(delta),
            )
            .into_any_element()
    };

    let backdrop = div()
        .id("projects-dialog-backdrop")
        .absolute()
        .inset_0()
        .flex()
        .items_center()
        .justify_center()
        .p(px(24.))
        .bg(p.scrim)
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(|app, _event, _window, cx| {
                app.close_projects_dialog(cx);
            }),
        )
        .child(panel);

    let animated_backdrop = if closing {
        backdrop
            .with_animation(
                "projects-backdrop-exit",
                Animation::new(DURATION_EXIT).with_easing(ease_in_out_emil),
                |el, delta| el.opacity(1.0 - delta),
            )
            .into_any_element()
    } else {
        backdrop
            .with_animation(
                "projects-backdrop-enter",
                Animation::new(DURATION_NORMAL).with_easing(ease_out_emil),
                |el, delta| el.opacity(delta),
            )
            .into_any_element()
    };

    Some(deferred(animated_backdrop).with_priority(3))
}
