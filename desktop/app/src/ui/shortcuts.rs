//! Diálogo modal de referência rápida de atalhos (`Ctrl+/`), espelhando o
//! `ui-shortcuts` do DeepSeek Harness: modal 480×560 sobre scrim, busca em
//! tempo real e keycaps agrupados.

use gpui::prelude::*;
use gpui::{
    Animation, AnimationExt, Context, Div, FontWeight, MouseButton, SharedString,
    StatefulInteractiveElement, Window, deferred, div, px,
};

use crate::app::Playground;
use crate::theme::{palette, radius};
use crate::ui::motion::{
    DURATION_EXIT, DURATION_NORMAL, DURATION_SHEET, ease_drawer, ease_in_out_emil, ease_out_emil,
    shadow_sheet,
};

/// Descrição de um atalho de teclado do aplicativo.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ShortcutItem {
    pub category: &'static str,
    pub label: &'static str,
    pub keys: &'static str,
}

pub const SHORTCUTS: &[ShortcutItem] = &[
    ShortcutItem {
        category: "Navegação",
        label: "Nova sessão",
        keys: "Ctrl + N",
    },
    ShortcutItem {
        category: "Navegação",
        label: "Buscar sessões na barra lateral",
        keys: "Ctrl + K",
    },
    ShortcutItem {
        category: "Navegação",
        label: "Recolher ou expandir barra lateral",
        keys: "Ctrl + B",
    },
    ShortcutItem {
        category: "Navegação",
        label: "Abrir ou fechar painel direito",
        keys: "Ctrl + J",
    },
    ShortcutItem {
        category: "Navegação",
        label: "Abrir ou fechar Configurações",
        keys: "Ctrl + ,",
    },
    ShortcutItem {
        category: "Navegação",
        label: "Referência rápida de atalhos",
        keys: "Ctrl + /",
    },
    ShortcutItem {
        category: "Conversa e Compositor",
        label: "Enviar mensagem (ou Ctrl+Enter se configurado)",
        keys: "Enter",
    },
    ShortcutItem {
        category: "Conversa e Compositor",
        label: "Inserir quebra de linha",
        keys: "Shift + Enter",
    },
    ShortcutItem {
        category: "Conversa e Compositor",
        label: "Comandos rápidos do harness",
        keys: "/",
    },
    ShortcutItem {
        category: "Conversa e Compositor",
        label: "Mencionar arquivo do workspace ou sessão",
        keys: "@",
    },
    ShortcutItem {
        category: "Conversa e Compositor",
        label: "Navegar histórico de mensagens enviadas",
        keys: "↑ / ↓",
    },
    ShortcutItem {
        category: "Conversa e Compositor",
        label: "Desfazer edição no compositor",
        keys: "Ctrl + Z",
    },
    ShortcutItem {
        category: "Painéis",
        label: "Fechar menu, modal ou painel em foco",
        keys: "Esc",
    },
    ShortcutItem {
        category: "Painéis",
        label: "Interromper geração em curso",
        keys: "Esc × 2",
    },
];

/// Filtra o catálogo de atalhos por categoria, rótulo ou combinação de teclas.
pub fn filter_shortcuts(query: &str) -> Vec<&'static ShortcutItem> {
    let needle = query.trim().to_lowercase();
    SHORTCUTS
        .iter()
        .filter(|item| {
            needle.is_empty()
                || item.label.to_lowercase().contains(&needle)
                || item.category.to_lowercase().contains(&needle)
                || item.keys.to_lowercase().contains(&needle)
        })
        .collect()
}

/// Renderiza o modal de referência rápida de atalhos quando `app.shortcuts_open` está ativo.
pub fn dialog(
    app: &Playground,
    window: &Window,
    cx: &mut Context<Playground>,
) -> Option<gpui::AnyElement> {
    if !app.shortcuts_open {
        return None;
    }

    let p = palette();
    let focus = app.shortcuts_search_focus.clone();
    let is_focused = focus.is_focused(window);
    let items = filter_shortcuts(&app.shortcuts_search);

    let search_bar = div()
        .id("shortcuts-search-input")
        .flex()
        .items_center()
        .gap(px(8.))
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
        .text_color(if app.shortcuts_search.is_empty() {
            p.label_caption
        } else {
            p.label_primary
        })
        .cursor_text()
        .track_focus(&focus)
        .on_click(cx.listener(|app, _event, window, _cx| {
            app.shortcuts_search_focus.focus(window);
        }))
        .on_key_down(cx.listener(|app, event: &gpui::KeyDownEvent, _window, cx| {
            match event.keystroke.key.as_str() {
                "backspace" => {
                    app.shortcuts_search.pop();
                    cx.stop_propagation();
                    cx.notify();
                }
                "escape" => {
                    app.shortcuts_open = false;
                    app.shortcuts_search.clear();
                    cx.stop_propagation();
                    cx.notify();
                }
                _ => {
                    if let Some(ch) = crate::ui::composer::key_to_char(event) {
                        app.shortcuts_search.push(ch);
                        cx.stop_propagation();
                        cx.notify();
                    }
                }
            }
        }))
        .child(div().text_color(p.label_caption).child("⌕"))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .child(if app.shortcuts_search.is_empty() {
                    "Filtrar atalhos por nome ou tecla…".to_string()
                } else {
                    app.shortcuts_search.clone()
                }),
        );

    let list_body = grouped_list(&items);

    let closing = app.shortcuts_closing;
    let panel_base = div()
        .id("shortcuts-dialog-panel")
        .w(px(480.))
        .max_h(px(560.))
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
                .pt(px(16.))
                .pb(px(12.))
                .border_b_1()
                .border_color(p.border_l2)
                .child(
                    div()
                        .text_size(px(16.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(p.label_primary)
                        .child("Atalhos de teclado"),
                )
                .child(
                    crate::ui::widgets::icon_tooltip(
                        div()
                            .id("shortcuts-dialog-close")
                            .cursor_pointer()
                            .flex()
                            .items_center()
                            .justify_center()
                            .size(px(26.))
                            .rounded(px(radius::SM))
                            .text_sm()
                            .text_color(p.label_caption)
                            .hover(|style| {
                                style
                                    .bg(palette().interactive_bg_hover)
                                    .text_color(palette().label_primary)
                            })
                            .on_click(cx.listener(|app, _event, _window, cx| {
                                app.shortcuts_search.clear();
                                app.close_shortcuts_dialog(cx);
                            }))
                            .child("×"),
                        "shortcuts-dialog-close",
                        "Fechar atalhos de teclado",
                        cx,
                    ),
                ),
        )
        .child(div().px(px(16.)).pt(px(12.)).child(search_bar))
        .child(
            div()
                .id("shortcuts-dialog-scroll")
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .p(px(16.))
                .child(list_body),
        );

    let panel = if closing {
        panel_base
            .with_animation(
                "shortcuts-panel-exit",
                Animation::new(DURATION_EXIT).with_easing(ease_in_out_emil),
                |el, delta| el.mt(px(12.0 * delta)).opacity(1.0 - delta),
            )
            .into_any_element()
    } else {
        panel_base
            .with_animation(
                "shortcuts-panel-enter",
                Animation::new(DURATION_SHEET).with_easing(ease_drawer),
                |el, delta| el.mt(px(16.0 * (1.0 - delta))).opacity(delta),
            )
            .into_any_element()
    };

    let backdrop = div()
        .id("shortcuts-dialog-backdrop")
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
                app.shortcuts_search.clear();
                app.close_shortcuts_dialog(cx);
            }),
        )
        .child(panel);

    let animated_backdrop = if closing {
        backdrop
            .with_animation(
                "shortcuts-backdrop-exit",
                Animation::new(DURATION_EXIT).with_easing(ease_in_out_emil),
                |el, delta| el.opacity(1.0 - delta),
            )
            .into_any_element()
    } else {
        backdrop
            .with_animation(
                "shortcuts-backdrop-enter",
                Animation::new(DURATION_NORMAL).with_easing(ease_out_emil),
                |el, delta| el.opacity(delta),
            )
            .into_any_element()
    };

    Some(deferred(animated_backdrop).into_any_element())
}

/// Linhas agrupadas por categoria, reutilizadas no diálogo e em Settings > Atalhos.
pub fn shortcuts_card_rows() -> Vec<Div> {
    let items: Vec<&'static ShortcutItem> = SHORTCUTS.iter().collect();
    items.into_iter().map(shortcut_row).collect()
}

fn grouped_list(items: &[&'static ShortcutItem]) -> Div {
    let p = palette();
    if items.is_empty() {
        return div()
            .py(px(24.))
            .text_center()
            .text_xs()
            .text_color(p.label_caption)
            .child("Nenhum atalho corresponde à busca.");
    }

    let mut container = div().flex().flex_col().gap(px(14.));
    let mut current_category: Option<&str> = None;
    let mut current_group: Option<Div> = None;

    for item in items {
        if current_category != Some(item.category) {
            if let Some(group) = current_group.take() {
                container = container.child(group);
            }
            current_category = Some(item.category);
            current_group = Some(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .child(
                        div()
                            .px(px(4.))
                            .pb(px(2.))
                            .text_xs()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(p.label_caption)
                            .child(item.category),
                    )
                    .child(shortcut_row(item)),
            );
        } else if let Some(group) = current_group.as_mut() {
            *group = std::mem::replace(group, div()).child(shortcut_row(item));
        }
    }
    if let Some(group) = current_group {
        container = container.child(group);
    }

    container
}

fn shortcut_row(item: &ShortcutItem) -> Div {
    let p = palette();
    div()
        .flex()
        .items_center()
        .justify_between()
        .gap(px(12.))
        .px(px(8.))
        .py(px(7.))
        .rounded(px(radius::SM))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .text_xs()
                .text_color(p.label_primary)
                .child(item.label),
        )
        .child(
            div()
                .px(px(8.))
                .py(px(3.))
                .rounded(px(5.))
                .bg(p.specific_selector)
                .border_1()
                .border_color(p.border_l2)
                .font_family("monospace")
                .text_size(px(11.))
                .text_color(p.label_secondary)
                .child(SharedString::from(item.keys)),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filter_shortcuts_matches_label_category_and_keys() {
        assert_eq!(filter_shortcuts("").len(), SHORTCUTS.len());
        assert!(!filter_shortcuts("nova sessão").is_empty());
        assert!(!filter_shortcuts("ctrl + /").is_empty());
        assert!(!filter_shortcuts("compositor").is_empty());
        assert!(filter_shortcuts("inexistente-xyz").is_empty());
    }
}
