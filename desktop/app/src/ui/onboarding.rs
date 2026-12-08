//! Assistente inicial animado (onboarding) exibido na primeira abertura do app.
//! Guia o usuário na escolha de tema, fluxo do compositor, primeiro projeto e modelo.

use std::path::PathBuf;

use gpui::prelude::*;
use gpui::{
    Animation, AnimationExt, Context, Deferred, Div, FontWeight, MouseButton, SharedString,
    StatefulInteractiveElement, Window, deferred, div, px,
};

use crate::app::Playground;
use crate::projects::format_workspace_path;
use crate::theme::{ThemeMode, alpha_of, mode, palette, radius, set_mode, solid};
use crate::ui::icons::{self, IconKind};
use crate::ui::motion::{
    DURATION_EXIT, DURATION_NORMAL, DURATION_SHEET, ease_drawer, ease_in_out_emil, ease_out_emil,
    shadow_cream_glow, shadow_sheet, stagger_progress,
};
use crate::ui::widgets::radio_dot;

const STEP_LABELS: [&str; 4] = ["Boas-vindas", "Aparência", "Projeto", "Conexão"];

/// Renderiza o modal animado de onboarding quando `app.onboarding_open` está ativo.
pub fn dialog(app: &Playground, window: &Window, cx: &mut Context<Playground>) -> Option<Deferred> {
    if !app.onboarding_open {
        return None;
    }

    let p = palette();
    let step = app.onboarding_step.min(3);
    let closing = app.onboarding_closing;

    let progress = div()
        .flex()
        .items_center()
        .gap(px(6.))
        .children((0..4).map(|idx| {
            let active = idx <= step;
            let current = idx == step;
            div()
                .flex_1()
                .flex()
                .flex_col()
                .gap(px(5.))
                .child(
                    div()
                        .h(px(4.))
                        .rounded_full()
                        .bg(if active {
                            p.brand_primary
                        } else {
                            p.border_l2
                        })
                        .when(current, |el| el.shadow(shadow_cream_glow())),
                )
                .child(
                    div()
                        .text_xs()
                        .font_weight(if current {
                            FontWeight::SEMIBOLD
                        } else {
                            FontWeight::NORMAL
                        })
                        .text_color(if current {
                            p.label_primary
                        } else if active {
                            p.label_secondary
                        } else {
                            p.label_caption
                        })
                        .child(STEP_LABELS[idx]),
                )
        }));

    let body: Div = match step {
        0 => step_welcome(),
        1 => step_preferences(app, cx),
        2 => step_project(app, window, cx),
        _ => step_model_and_connection(app, cx),
    };

    let animated_body = body.with_animation(
        ("onboarding-step-body", step),
        Animation::new(DURATION_NORMAL).with_easing(ease_out_emil),
        |el, delta| el.mt(px(12.0 * (1.0 - delta))).opacity(delta),
    );

    let header = div()
        .flex()
        .items_center()
        .justify_between()
        .px(px(22.))
        .pt(px(18.))
        .pb(px(12.))
        .border_b_1()
        .border_color(p.border_l1)
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(10.))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_center()
                        .size(px(28.))
                        .rounded(px(8.))
                        .bg(alpha_of(p.brand_primary, 0.16))
                        .border_1()
                        .border_color(alpha_of(p.brand_primary, 0.45))
                        .text_xs()
                        .font_weight(FontWeight::BOLD)
                        .text_color(p.brand_primary)
                        .child("N"),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .child(
                            div()
                                .text_sm()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(p.label_primary)
                                .child("Configuração inicial"),
                        )
                        .child(
                            div()
                                .text_xs()
                                .text_color(p.label_caption)
                                .child(format!("Etapa {} de 4", step + 1)),
                        ),
                ),
        )
        .child(
            div()
                .id("onboarding-skip-btn")
                .cursor_pointer()
                .px(px(10.))
                .py(px(5.))
                .rounded(px(radius::SM))
                .text_xs()
                .text_color(p.label_caption)
                .hover(|style| {
                    style
                        .bg(palette().interactive_bg_hover)
                        .text_color(palette().label_primary)
                })
                .on_click(cx.listener(|app, _event, _window, cx| {
                    app.close_onboarding(true, cx);
                }))
                .child("Pular"),
        );

    let footer = div()
        .flex()
        .items_center()
        .justify_between()
        .px(px(22.))
        .py(px(14.))
        .border_t_1()
        .border_color(p.border_l1)
        .bg(p.bg_layer_1)
        .child(if step > 0 {
            div()
                .id("onboarding-back-btn")
                .cursor_pointer()
                .px(px(14.))
                .h(px(34.))
                .flex()
                .items_center()
                .rounded(px(radius::MD))
                .bg(p.bg_layer_2)
                .border_1()
                .border_color(p.border_l3)
                .text_sm()
                .font_weight(FontWeight::MEDIUM)
                .text_color(p.label_primary)
                .hover(|style| style.bg(palette().interactive_bg_hover))
                .on_click(cx.listener(|app, _event, _window, cx| {
                    app.prev_onboarding_step(cx);
                }))
                .child("Voltar")
                .into_any_element()
        } else {
            div()
                .text_xs()
                .text_color(p.label_caption)
                .child("Leva menos de 30 segundos")
                .into_any_element()
        })
        .child(
            div()
                .id("onboarding-next-btn")
                .cursor_pointer()
                .px(px(18.))
                .h(px(36.))
                .flex()
                .items_center()
                .gap(px(6.))
                .rounded(px(radius::MD))
                .bg(p.brand_primary)
                .shadow(shadow_cream_glow())
                .text_sm()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(p.label_on_color)
                .hover(|style| style.opacity(0.92))
                .active(|style| style.opacity(0.84))
                .on_click(cx.listener(|app, _event, _window, cx| {
                    app.next_onboarding_step(cx);
                }))
                .child(if step >= 3 {
                    "Concluir e começar"
                } else if step == 0 {
                    "Começar configuração"
                } else {
                    "Continuar"
                }),
        );

    let panel_base = div()
        .id("onboarding-dialog-panel")
        .w(px(620.))
        .max_w_full()
        .flex()
        .flex_col()
        .rounded(px(radius::XL))
        .overflow_hidden()
        .bg(p.surface_floating)
        .border_1()
        .border_color(p.border_l3)
        .shadow(shadow_sheet())
        .occlude()
        .on_mouse_down(MouseButton::Left, |_event, _window, cx| {
            cx.stop_propagation();
        })
        .child(header)
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(18.))
                .px(px(22.))
                .py(px(18.))
                .child(progress)
                .child(div().min_h(px(270.)).child(animated_body)),
        )
        .child(footer);

    let panel = if closing {
        panel_base
            .with_animation(
                "onboarding-panel-exit",
                Animation::new(DURATION_EXIT).with_easing(ease_in_out_emil),
                |el, delta| el.mt(px(12.0 * delta)).opacity(1.0 - delta),
            )
            .into_any_element()
    } else {
        panel_base
            .with_animation(
                "onboarding-panel-enter",
                Animation::new(DURATION_SHEET).with_easing(ease_drawer),
                |el, delta| el.mt(px(18.0 * (1.0 - delta))).opacity(delta),
            )
            .into_any_element()
    };

    let backdrop = div()
        .id("onboarding-dialog-backdrop")
        .absolute()
        .inset_0()
        .flex()
        .items_center()
        .justify_center()
        .p(px(24.))
        .bg(p.scrim)
        .child(panel);

    let animated_backdrop = if closing {
        backdrop
            .with_animation(
                "onboarding-backdrop-exit",
                Animation::new(DURATION_EXIT).with_easing(ease_in_out_emil),
                |el, delta| el.opacity(1.0 - delta),
            )
            .into_any_element()
    } else {
        backdrop
            .with_animation(
                "onboarding-backdrop-enter",
                Animation::new(DURATION_NORMAL).with_easing(ease_out_emil),
                |el, delta| el.opacity(delta),
            )
            .into_any_element()
    };

    Some(deferred(animated_backdrop).with_priority(4))
}

fn step_welcome() -> Div {
    let p = palette();
    let features = [
        (
            IconKind::Bolt,
            "Agente & Ferramentas",
            "Converse com modelos NVIDIA, revise planos e aprove ações com segurança.",
            0.0_f32,
        ),
        (
            IconKind::Folder,
            "Projetos & Workspace",
            "Navegue arquivos do seu repositório e troque de projeto sem reiniciar o app.",
            0.16_f32,
        ),
        (
            IconKind::Terminal,
            "Terminal PTY Integrado",
            "Shell interativo direto no painel lateral, conectado à pasta do projeto.",
            0.32_f32,
        ),
    ];

    div()
        .flex()
        .flex_col()
        .gap(px(16.))
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(6.))
                .child(
                    div()
                        .text_xl()
                        .font_weight(FontWeight::BOLD)
                        .text_color(p.label_primary)
                        .child("Bem-vindo ao NOVIDIA"),
                )
                .child(
                    div()
                        .text_sm()
                        .text_color(p.label_secondary)
                        .child("Vamos preparar sua aparência, seu primeiro projeto e o modelo padrão em poucos passos."),
                ),
        )
        .child(
            div().flex().flex_col().gap(px(8.)).children(
                features
                    .into_iter()
                    .enumerate()
                    .map(|(idx, (icon_kind, title, desc, delay))| {
                        div()
                            .flex()
                            .items_start()
                            .gap(px(12.))
                            .p(px(12.))
                            .rounded(px(radius::MD))
                            .bg(p.bg_layer_1)
                            .border_1()
                            .border_color(p.border_l2)
                            .child(
                                div()
                                    .flex()
                                    .flex_none()
                                    .items_center()
                                    .justify_center()
                                    .size(px(32.))
                                    .rounded(px(radius::SM))
                                    .bg(alpha_of(p.brand_primary, 0.14))
                                    .child(icons::icon(icon_kind, 16., p.brand_primary)),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap(px(2.))
                                    .child(
                                        div()
                                            .text_sm()
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(p.label_primary)
                                            .child(title),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(p.label_caption)
                                            .child(desc),
                                    ),
                            )
                            .with_animation(
                                ("onboarding-feature-card", idx),
                                Animation::new(DURATION_SHEET).with_easing(ease_out_emil),
                                move |el, delta| {
                                    let local = stagger_progress(delta, delay);
                                    el.mt(px(10.0 * (1.0 - local))).opacity(local)
                                },
                            )
                    }),
            ),
        )
}

fn step_preferences(app: &Playground, cx: &mut Context<Playground>) -> Div {
    let p = palette();
    let dark_active = mode() == ThemeMode::Dark;
    let enter_active = app.layout.enter_to_send;

    div()
        .flex()
        .flex_col()
        .gap(px(16.))
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(4.))
                .child(
                    div()
                        .text_lg()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(p.label_primary)
                        .child("Aparência e fluxo"),
                )
                .child(
                    div()
                        .text_sm()
                        .text_color(p.label_secondary)
                        .child("Escolha o tema visual e como prefere enviar mensagens no compositor."),
                ),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(8.))
                .child(
                    div()
                        .text_xs()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(p.label_caption)
                        .child("TEMA DA INTERFACE"),
                )
                .child(
                    div()
                        .flex()
                        .gap(px(10.))
                        .child(choice_card(
                            "onboarding-theme-dark",
                            "Escuro",
                            "Contraste confortável para longas sessões",
                            dark_active,
                            Some(theme_preview_dot(0x11100F, 0xF2E4CB)),
                            cx.listener(|_app, _event, _window, cx| {
                                set_mode(ThemeMode::Dark);
                                cx.notify();
                            }),
                        ))
                        .child(choice_card(
                            "onboarding-theme-light",
                            "Claro",
                            "Superfície limpa para ambientes iluminados",
                            !dark_active,
                            Some(theme_preview_dot(0xFAF7F2, 0x7A6348)),
                            cx.listener(|_app, _event, _window, cx| {
                                set_mode(ThemeMode::Light);
                                cx.notify();
                            }),
                        )),
                ),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(8.))
                .child(
                    div()
                        .text_xs()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(p.label_caption)
                        .child("ENVIO NO COMPOSITOR"),
                )
                .child(
                    div()
                        .flex()
                        .gap(px(10.))
                        .child(choice_card(
                            "onboarding-send-enter",
                            "Enter envia",
                            "Shift+Enter para quebra de linha",
                            enter_active,
                            None,
                            cx.listener(|app, _event, _window, cx| {
                                app.layout.set_enter_to_send(true);
                                cx.notify();
                            }),
                        ))
                        .child(choice_card(
                            "onboarding-send-ctrl",
                            "Ctrl+Enter envia",
                            "Enter insere nova linha livremente",
                            !enter_active,
                            None,
                            cx.listener(|app, _event, _window, cx| {
                                app.layout.set_enter_to_send(false);
                                cx.notify();
                            }),
                        )),
                ),
        )
}

fn step_project(app: &Playground, window: &Window, cx: &mut Context<Playground>) -> Div {
    let p = palette();
    let focus = app.onboarding_project_focus.clone();
    let is_focused = focus.is_focused(window);
    let active_project = app.projects.active_project();

    let path_input = div()
        .id("onboarding-project-input")
        .flex()
        .items_center()
        .flex_1()
        .min_w_0()
        .h(px(38.))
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
        .text_color(if app.onboarding_project_input.is_empty() {
            p.label_caption
        } else {
            p.label_primary
        })
        .cursor_text()
        .track_focus(&focus)
        .on_click(cx.listener(|app, _event, window, _cx| {
            app.onboarding_project_focus.focus(window);
        }))
        .on_key_down(cx.listener(|app, event: &gpui::KeyDownEvent, _window, cx| {
            match event.keystroke.key.as_str() {
                "backspace" => {
                    app.onboarding_project_input.pop();
                    app.onboarding_error = None;
                    cx.stop_propagation();
                    cx.notify();
                }
                "enter" | "return" => {
                    let raw = app.onboarding_project_input.trim().to_string();
                    if !raw.is_empty() {
                        app.apply_onboarding_project(PathBuf::from(raw), cx);
                    }
                    cx.stop_propagation();
                }
                _ => {
                    if let Some(ch) = crate::ui::composer::key_to_char(event) {
                        app.onboarding_project_input.push(ch);
                        app.onboarding_error = None;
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
                .child(if app.onboarding_project_input.is_empty() {
                    "Ex.: ~/projetos/meu-app".to_string()
                } else {
                    app.onboarding_project_input.clone()
                }),
        );

    let mut suggestions = Vec::new();
    let current_ws = app.projects.active_workspace();
    suggestions.push(("Pasta atual", current_ws.clone()));
    if let Some(home) = std::env::var_os("HOME").map(PathBuf::from) {
        let projects_dir = home.join("projetos");
        if projects_dir.is_dir() && projects_dir != current_ws {
            suggestions.push(("~/projetos", projects_dir));
        }
        let docs_dir = home.join("Documents");
        if docs_dir.is_dir() && docs_dir != current_ws {
            suggestions.push(("~/Documents", docs_dir));
        }
    }

    div()
        .flex()
        .flex_col()
        .gap(px(14.))
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(4.))
                .child(
                    div()
                        .text_lg()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(p.label_primary)
                        .child("Seu primeiro projeto"),
                )
                .child(
                    div()
                        .text_sm()
                        .text_color(p.label_secondary)
                        .child("Defina a pasta raiz (`workdir`) onde o agente e o terminal vão atuar."),
                ),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .child(path_input)
                .child(
                    div()
                        .id("onboarding-browse-btn")
                        .cursor_pointer()
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .h(px(38.))
                        .px(px(12.))
                        .rounded(px(radius::MD))
                        .bg(p.bg_layer_2)
                        .border_1()
                        .border_color(p.border_l3)
                        .text_sm()
                        .text_color(p.label_primary)
                        .hover(|style| style.bg(palette().interactive_bg_hover))
                        .on_click(cx.listener(|app, _event, _window, cx| {
                            app.browse_onboarding_directory(cx);
                        }))
                        .child(icons::icon(IconKind::Folder, 14., p.brand_primary))
                        .child("Escolher…"),
                )
                .child(
                    div()
                        .id("onboarding-apply-project-btn")
                        .cursor_pointer()
                        .flex()
                        .items_center()
                        .h(px(38.))
                        .px(px(14.))
                        .rounded(px(radius::MD))
                        .bg(p.bg_layer_3)
                        .border_1()
                        .border_color(p.border_l3)
                        .text_sm()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(p.label_primary)
                        .hover(|style| style.bg(palette().interactive_bg_hover))
                        .on_click(cx.listener(|app, _event, _window, cx| {
                            let raw = app.onboarding_project_input.trim().to_string();
                            if !raw.is_empty() {
                                app.apply_onboarding_project(PathBuf::from(raw), cx);
                            }
                        }))
                        .child("Aplicar"),
                ),
        )
        .when_some(app.onboarding_error.clone(), |el, err| {
            el.child(
                div()
                    .px(px(10.))
                    .py(px(7.))
                    .rounded(px(radius::SM))
                    .bg(alpha_of(p.state_error, 0.14))
                    .text_xs()
                    .text_color(p.state_error)
                    .child(err),
            )
        })
        .child(
            div()
                .flex()
                .flex_wrap()
                .gap(px(6.))
                .children(suggestions.into_iter().enumerate().map(|(idx, (label, path))| {
                    let display = format_workspace_path(&path);
                    div()
                        .id(SharedString::from(format!("onboarding-quick-ws-{}", idx)))
                        .cursor_pointer()
                        .px(px(10.))
                        .py(px(5.))
                        .rounded(px(radius::SM))
                        .bg(p.bg_layer_1)
                        .border_1()
                        .border_color(p.border_l2)
                        .text_xs()
                        .text_color(p.label_secondary)
                        .hover(|style| {
                            style
                                .bg(palette().interactive_bg_hover)
                                .text_color(palette().label_primary)
                        })
                        .on_click(cx.listener(move |app, _event, _window, cx| {
                            app.apply_onboarding_project(path.clone(), cx);
                        }))
                        .child(format!("{label}: {display}"))
                })),
        )
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .p(px(12.))
                .rounded(px(radius::MD))
                .bg(p.bg_layer_1)
                .border_1()
                .border_color(p.border_l2)
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(2.))
                        .child(
                            div()
                                .text_xs()
                                .text_color(p.label_caption)
                                .child("Workspace ativo"),
                        )
                        .child(
                            div()
                                .text_sm()
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(p.label_primary)
                                .child(
                                    active_project
                                        .map(|proj| {
                                            format!(
                                                "{} ({})",
                                                proj.name,
                                                format_workspace_path(&proj.path)
                                            )
                                        })
                                        .unwrap_or_else(|| app.active_workspace_display()),
                                ),
                        ),
                )
                .child(
                    div()
                        .px(px(8.))
                        .py(px(3.))
                        .rounded(px(radius::SM))
                        .bg(alpha_of(p.state_success, 0.16))
                        .text_xs()
                        .text_color(p.state_success)
                        .child("Pronto"),
                ),
        )
}

fn step_model_and_connection(app: &Playground, cx: &mut Context<Playground>) -> Div {
    let p = palette();
    let selected_id = app.selected_model.clone();

    let mut choices = div().flex().flex_col().gap(px(6.)).child(choice_card(
        "onboarding-model-auto",
        "Automático (recomendado)",
        "Usa o roteamento padrão do proxy NVIDIA",
        selected_id.is_none(),
        None,
        cx.listener(|app, _event, _window, cx| {
            app.select_model(None, cx);
        }),
    ));

    for (idx, model) in app.models.iter().take(4).enumerate() {
        let model_id = model.id.clone();
        let active = selected_id.as_deref() == Some(model_id.as_str());
        let subtitle = model
            .context_length
            .map(|len| format!("Contexto: {} tokens", len))
            .unwrap_or_else(|| "Modelo NVIDIA".to_string());
        choices = choices.child(choice_card(
            SharedString::from(format!("onboarding-model-{}", idx)),
            model.id.clone(),
            subtitle,
            active,
            None,
            cx.listener(move |app, _event, _window, cx| {
                app.select_model(Some(model_id.clone()), cx);
            }),
        ));
    }

    div()
        .flex()
        .flex_col()
        .gap(px(14.))
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(4.))
                .child(
                    div()
                        .text_lg()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(p.label_primary)
                        .child("Conexão e modelo padrão"),
                )
                .child(
                    div()
                        .text_sm()
                        .text_color(p.label_secondary)
                        .child("Confira o status do host local e escolha seu modelo inicial."),
                ),
        )
        .child(
            div()
                .flex()
                .gap(px(10.))
                .child(status_pill("Proxy NVIDIA", app.online))
                .child(status_pill("Host do agente", app.host_online)),
        )
        .child(
            div()
                .id("onboarding-models-scroll")
                .max_h(px(195.))
                .overflow_y_scroll()
                .child(choices),
        )
}

fn status_pill(label: &str, ok: bool) -> Div {
    let p = palette();
    div()
        .flex_1()
        .flex()
        .items_center()
        .gap(px(8.))
        .px(px(12.))
        .py(px(9.))
        .rounded(px(radius::MD))
        .bg(p.bg_layer_1)
        .border_1()
        .border_color(p.border_l2)
        .child(div().size(px(8.)).rounded_full().flex_none().bg(if ok {
            p.state_success
        } else {
            p.approval_amber
        }))
        .child(
            div()
                .text_xs()
                .font_weight(FontWeight::MEDIUM)
                .text_color(p.label_primary)
                .child(label.to_string()),
        )
        .child(
            div()
                .ml_auto()
                .text_xs()
                .text_color(if ok { p.state_success } else { p.label_caption })
                .child(if ok { "Conectado" } else { "Iniciando…" }),
        )
}

fn choice_card(
    id: impl Into<SharedString>,
    title: impl Into<SharedString>,
    subtitle: impl Into<SharedString>,
    selected: bool,
    leading: Option<Div>,
    on_click: impl Fn(&gpui::ClickEvent, &mut Window, &mut gpui::App) + 'static,
) -> gpui::Stateful<Div> {
    let p = palette();
    div()
        .id(id.into())
        .flex_1()
        .cursor_pointer()
        .flex()
        .items_center()
        .gap(px(10.))
        .px(px(12.))
        .py(px(10.))
        .rounded(px(radius::MD))
        .bg(if selected {
            alpha_of(p.state_business_primary, 0.12)
        } else {
            p.bg_layer_1
        })
        .border_1()
        .border_color(if selected {
            p.state_business_primary
        } else {
            p.border_l2
        })
        .hover(|style| style.bg(palette().interactive_bg_hover))
        .active(|style| style.bg(palette().interactive_bg_active))
        .on_click(on_click)
        .child(radio_dot(selected))
        .when_some(leading, |el, lead| el.child(lead))
        .child(
            div()
                .flex()
                .flex_col()
                .min_w_0()
                .flex_1()
                .gap(px(1.))
                .child(
                    div()
                        .truncate()
                        .text_sm()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(p.label_primary)
                        .child(title.into()),
                )
                .child(
                    div()
                        .truncate()
                        .text_xs()
                        .text_color(p.label_caption)
                        .child(subtitle.into()),
                ),
        )
}

fn theme_preview_dot(bg_hex: u32, accent_hex: u32) -> Div {
    div()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(14.))
        .rounded_full()
        .bg(solid(bg_hex))
        .border_1()
        .border_color(palette().border_l3)
        .child(div().size(px(6.)).rounded_full().bg(solid(accent_hex)))
}
