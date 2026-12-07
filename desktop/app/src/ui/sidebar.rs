//! Barra lateral do frame, no visual do harness: fundo dedicado, marca com
//! badge de versão copiável, botão de nova sessão, rows de painéis globais,
//! navegador de sessões com fixação/arquivamento e rodapé com atalhos e
//! configurações.

use gpui::prelude::*;
use gpui::{
    Animation, AnimationExt, ClipboardItem, Context, Div, ElementId, FontWeight, Rgba,
    SharedString, Stateful, StatefulInteractiveElement, Window, div, px,
};

use crate::app::{Playground, Section};
use crate::backend::BackendState;
use crate::host::HostSession;
use crate::theme::{alpha_of, palette, radius, type_size};
use crate::ui::icons::{self, IconKind};
use crate::ui::motion::{DURATION_CURSOR, ease_out_apple, shadow_cream_glow};

/// Altura das rows de painel.
const ROW_HEIGHT: f32 = 36.;
/// Altura do botão "Nova sessão".
const NEW_SESSION_HEIGHT: f32 = 40.;
/// Altura do trigger de configurações no rodapé.
const FOOTER_HEIGHT: f32 = 40.;
/// Tamanho dos controles quadrados no trilho recolhido.
const RAIL_CONTROL_SIZE: f32 = 36.;

/// Ícone vetorial que identifica cada painel na navegação.
fn section_icon_kind(section: Section) -> IconKind {
    match section {
        Section::Conversation => IconKind::Chat,
        Section::Proxy => IconKind::Layers,
        Section::Automation => IconKind::Gear,
        Section::Plugins => IconKind::Puzzle,
        Section::Settings => IconKind::Gear,
    }
}

/// Formata os metadados secundários de uma sessão sem separadores pendentes.
pub fn session_meta(session: &HostSession) -> String {
    let model = session.model.trim();
    let short_model = if model.is_empty() {
        "Automático".to_string()
    } else if let Some((_, tail)) = model.rsplit_once('/') {
        if tail.is_empty() {
            model.to_string()
        } else {
            tail.to_string()
        }
    } else {
        model.to_string()
    };

    let short_id: String = session.id.chars().take(8).collect();
    let time_hint = format_updated_hint(&session.updated_at);

    match (short_id.is_empty(), time_hint) {
        (true, Some(when)) => format!("{} · {}", short_model, when),
        (true, None) => short_model,
        (false, Some(when)) => format!("{} · {}", short_model, when),
        (false, None) => format!("{} · {}", short_model, short_id),
    }
}

/// Extrai data/hora curta de um timestamp ISO (`HH:MM`).
fn format_updated_hint(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Some((_, time)) = trimmed.split_once('T') {
        let hhmm: String = time.chars().take(5).collect();
        if hhmm.len() == 5 && hhmm.contains(':') {
            return Some(hhmm);
        }
    }
    None
}

/// Anel de foco discreto para os itens acionáveis da sidebar.
fn focused(style: gpui::StyleRefinement) -> gpui::StyleRefinement {
    style.border_color(palette().border_selected)
}

/// Barra lateral completa.
pub fn sidebar(app: &Playground, window: &Window, cx: &mut Context<Playground>) -> Div {
    let p = palette();
    div()
        .flex()
        .flex_col()
        .size_full()
        .bg(p.specific_sidebar_fill)
        .border_r_1()
        .border_color(p.border_l1)
        .px(px(8.))
        .py(px(6.))
        .child(brand_row(app, cx))
        .child(new_session_button(cx))
        .child(
            // Área rolável: navegação de painéis + navegador de sessões.
            div()
                .id("sidebar-scroll")
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .flex()
                .flex_col()
                .gap(px(12.))
                .pt(px(8.))
                .child(section_nav(app, cx))
                .child(session_browser(app, window, cx)),
        )
        .child(footer(app, cx))
}

/// Trilho compacto de ícones (56px) quando a sidebar está recolhida em telas médias/largas.
pub fn sidebar_rail(app: &Playground, cx: &mut Context<Playground>) -> Div {
    let p = palette();
    let main_sections: Vec<_> = Section::ALL
        .iter()
        .copied()
        .filter(|section| *section != Section::Settings)
        .map(|section| rail_section_button(app, section, cx))
        .collect();

    let settings_active = app.section == Section::Settings;

    div()
        .flex()
        .flex_col()
        .items_center()
        .size_full()
        .bg(p.specific_sidebar_fill)
        .border_r_1()
        .border_color(p.border_l2)
        .py(px(10.))
        .px(px(8.))
        .gap(px(8.))
        .child(
            div()
                .id("rail-expand-brand")
                .cursor_pointer()
                .flex()
                .items_center()
                .justify_center()
                .size(px(RAIL_CONTROL_SIZE))
                .rounded(px(radius::MD))
                .text_size(px(16.))
                .font_weight(FontWeight::BOLD)
                .text_color(p.label_primary)
                .hover(|style| style.bg(palette().interactive_bg_hover))
                .active(|style| style.bg(palette().interactive_bg_active))
                .on_click(cx.listener(|app, _event, _window, cx| {
                    app.layout.toggle_sidebar();
                    cx.notify();
                }))
                .child("N"),
        )
        .child(
            div()
                .id("rail-new-session")
                .cursor_pointer()
                .flex()
                .items_center()
                .justify_center()
                .size(px(RAIL_CONTROL_SIZE))
                .rounded(px(radius::MD))
                .bg(p.brand_primary)
                .shadow(shadow_cream_glow())
                .hover(|style| style.bg(palette().brand_primary_hover))
                .active(|style| style.opacity(0.88))
                .on_click(cx.listener(|app, _event, window, cx| {
                    app.create_session(cx);
                    app.focus.focus(window);
                }))
                .child(icons::icon(IconKind::Plus, 15., p.label_on_color)),
        )
        .child(div().w(px(24.)).h(px(1.)).bg(p.border_l2).my(px(2.)))
        .child(
            div()
                .flex_1()
                .flex()
                .flex_col()
                .items_center()
                .gap(px(4.))
                .children(main_sections),
        )
        .child(
            div()
                .id("rail-expand-button")
                .cursor_pointer()
                .flex()
                .items_center()
                .justify_center()
                .size(px(RAIL_CONTROL_SIZE))
                .rounded(px(radius::MD))
                .text_size(px(13.))
                .text_color(p.label_tertiary)
                .hover(|style| {
                    style
                        .bg(palette().interactive_bg_hover)
                        .text_color(palette().label_primary)
                })
                .active(|style| style.bg(palette().interactive_bg_active))
                .on_click(cx.listener(|app, _event, _window, cx| {
                    app.layout.toggle_sidebar();
                    cx.notify();
                }))
                .child("▸"),
        )
        .child(
            div()
                .id("rail-shortcuts")
                .cursor_pointer()
                .flex()
                .items_center()
                .justify_center()
                .size(px(RAIL_CONTROL_SIZE))
                .rounded(px(radius::MD))
                .bg(if app.shortcuts_open {
                    p.sidebar_nav_item_active
                } else {
                    Rgba {
                        a: 0.,
                        ..p.specific_sidebar_fill
                    }
                })
                .hover(|style| style.bg(palette().interactive_bg_hover))
                .active(|style| style.bg(palette().interactive_bg_active))
                .on_click(cx.listener(|app, _event, window, cx| {
                    app.toggle_shortcuts_dialog(window, cx);
                }))
                .child(icons::icon(
                    IconKind::Bolt,
                    15.,
                    if app.shortcuts_open {
                        p.brand_primary
                    } else {
                        p.label_tertiary
                    },
                )),
        )
        .child(
            div()
                .id("rail-settings")
                .cursor_pointer()
                .flex()
                .items_center()
                .justify_center()
                .size(px(RAIL_CONTROL_SIZE))
                .rounded(px(radius::MD))
                .bg(if settings_active {
                    p.sidebar_nav_item_active
                } else {
                    Rgba {
                        a: 0.,
                        ..p.specific_sidebar_fill
                    }
                })
                .hover(|style| style.bg(palette().interactive_bg_hover))
                .active(|style| style.bg(palette().interactive_bg_active))
                .on_click(cx.listener(|app, _event, _window, cx| {
                    app.section = Section::Settings;
                    cx.notify();
                }))
                .child(icons::icon(
                    section_icon_kind(Section::Settings),
                    15.,
                    if settings_active {
                        p.brand_primary
                    } else {
                        p.label_tertiary
                    },
                )),
        )
}

fn rail_section_button(
    app: &Playground,
    section: Section,
    cx: &mut Context<Playground>,
) -> Stateful<Div> {
    let active = app.section == section;
    let p = palette();
    div()
        .id(SharedString::from(format!(
            "rail-section-{}",
            section.label()
        )))
        .cursor_pointer()
        .flex()
        .items_center()
        .justify_center()
        .size(px(RAIL_CONTROL_SIZE))
        .rounded(px(radius::MD))
        .bg(if active {
            p.sidebar_nav_item_active
        } else {
            Rgba {
                a: 0.,
                ..p.specific_sidebar_fill
            }
        })
        .hover(move |style| {
            style.bg(if active {
                palette().interactive_bg_active
            } else {
                palette().interactive_bg_hover
            })
        })
        .active(|style| style.bg(palette().interactive_bg_active))
        .on_click(cx.listener(move |app, _event, _window, cx| {
            app.section = section;
            cx.notify();
        }))
        .child(icons::icon(
            section_icon_kind(section),
            15.,
            if active {
                p.brand_primary
            } else {
                p.label_tertiary
            },
        ))
}

/// Linha da marca (~60px): monograma + NOVIDIA + badge de versão copiável + botão recolher.
fn brand_row(app: &Playground, cx: &mut Context<Playground>) -> Div {
    let p = palette();
    let is_drawer = app.layout.is_narrow();
    let version = format!("v{}", env!("CARGO_PKG_VERSION"));
    let version_copy = version.clone();

    div()
        .flex()
        .items_center()
        .justify_between()
        .h(px(60.))
        .flex_none()
        .pl(px(6.))
        .pr(px(4.))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(6.))
                .min_w_0()
                .child(
                    div()
                        .id("sidebar-brand")
                        .cursor_pointer()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .px(px(6.))
                        .py(px(4.))
                        .rounded(px(radius::SM))
                        .tab_index(0)
                        .focus(focused)
                        .hover(|style| style.bg(palette().interactive_bg_hover))
                        .active(|style| style.bg(palette().interactive_bg_active))
                        .on_click(cx.listener(|app, _event, _window, cx| {
                            app.section = Section::Conversation;
                            app.layout.narrow_expanded = false;
                            cx.notify();
                        }))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .justify_center()
                                .size(px(24.))
                                .rounded(px(6.))
                                .bg(p.brand_primary)
                                .text_size(px(13.))
                                .font_weight(FontWeight::BOLD)
                                .text_color(p.label_on_color)
                                .child("N"),
                        )
                        .child(
                            div()
                                .text_size(px(type_size::BRAND))
                                .line_height(px(24.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(p.label_primary)
                                .child("NOVIDIA"),
                        ),
                )
                .child(
                    div()
                        .id("sidebar-version-badge")
                        .cursor_pointer()
                        .px(px(8.))
                        .py(px(2.))
                        .rounded_full()
                        .bg(p.bg_layer_1)
                        .border_1()
                        .border_color(p.border_l2)
                        .text_size(px(11.))
                        .font_family("monospace")
                        .text_color(p.label_tertiary)
                        .hover(|style| {
                            style
                                .bg(palette().interactive_bg_hover)
                                .text_color(palette().label_primary)
                        })
                        .on_click(cx.listener(move |app, _event, _window, cx| {
                            cx.write_to_clipboard(ClipboardItem::new_string(version_copy.clone()));
                            app.notify_toast("Versão copiada.", cx);
                        }))
                        .child(version),
                ),
        )
        .child(
            div()
                .id("sidebar-collapse-btn")
                .cursor_pointer()
                .flex()
                .items_center()
                .justify_center()
                .size(px(28.))
                .rounded(px(radius::SM))
                .hover(|style| style.bg(palette().interactive_bg_hover))
                .active(|style| style.bg(palette().interactive_bg_active))
                .on_click(cx.listener(|app, _event, _window, cx| {
                    app.layout.toggle_sidebar();
                    cx.notify();
                }))
                .child(icons::icon(
                    if is_drawer {
                        IconKind::Close
                    } else {
                        IconKind::SidebarToggle
                    },
                    15.,
                    p.label_tertiary,
                )),
        )
}

/// Botão "Nova sessão": 40px, raio 12, fundo sólido warm cream com brilho suave.
fn new_session_button(cx: &mut Context<Playground>) -> Stateful<Div> {
    let p = palette();
    div()
        .id("sidebar-new-session")
        .group("new-session")
        .flex()
        .items_center()
        .justify_between()
        .flex_none()
        .w_full()
        .h(px(NEW_SESSION_HEIGHT))
        .px(px(14.))
        .rounded(px(radius::MD))
        .bg(p.brand_primary)
        .shadow(shadow_cream_glow())
        .cursor_pointer()
        .tab_index(0)
        .focus(focused)
        .hover(|style| style.bg(palette().brand_primary_hover))
        .active(|style| style.opacity(0.88))
        .on_click(cx.listener(|app, _event, window, cx| {
            app.create_session(cx);
            app.focus.focus(window);
        }))
        .on_key_down(cx.listener(|app, event: &gpui::KeyDownEvent, window, cx| {
            if matches!(event.keystroke.key.as_str(), "enter" | "return" | "space") {
                app.create_session(cx);
                app.focus.focus(window);
            }
        }))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(10.))
                .child(icons::icon(IconKind::Plus, 15., p.label_on_color))
                .child(
                    div()
                        .text_size(px(type_size::BODY))
                        .line_height(px(22.))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(p.label_on_color)
                        .child("Nova sessão"),
                ),
        )
        .child(
            div()
                .px(px(6.))
                .py(px(1.))
                .rounded(px(5.))
                .bg(alpha_of(p.label_on_color, 0.12))
                .text_size(px(11.))
                .line_height(px(16.))
                .text_color(alpha_of(p.label_on_color, 0.72))
                .opacity(0.)
                .group_hover("new-session", |style| style.opacity(1.))
                .child("Ctrl N"),
        )
}

/// Cabeçalho de um grupo da navegação.
fn nav_label(text: &str) -> Div {
    div()
        .px(px(8.))
        .pt(px(4.))
        .pb(px(2.))
        .text_size(px(type_size::CAPTION))
        .line_height(px(18.))
        .font_weight(FontWeight::MEDIUM)
        .text_color(palette().label_caption)
        .child(text.to_string())
}

/// Navegação dos painéis globais logo abaixo de Nova sessão.
fn section_nav(app: &Playground, cx: &mut Context<Playground>) -> Div {
    let items = Section::ALL
        .iter()
        .copied()
        .filter(|section| *section != Section::Settings)
        .map(|section| section_item(app, section, cx));

    div().flex().flex_col().gap(px(2.)).children(items)
}

/// Row de um painel global: 36px, raio 12, ícone vetorial 16px + rótulo.
fn section_item(app: &Playground, section: Section, cx: &mut Context<Playground>) -> Stateful<Div> {
    let active = app.section == section;
    let p = palette();
    div()
        .flex()
        .items_center()
        .gap(px(12.))
        .h(px(ROW_HEIGHT))
        .flex_none()
        .px(px(10.))
        .rounded(px(radius::MD))
        .bg(if active {
            p.sidebar_nav_item_active
        } else {
            Rgba {
                a: 0.,
                ..p.specific_sidebar_fill
            }
        })
        .cursor_pointer()
        .id(ElementId::from(SharedString::from(format!(
            "sidebar-section-{}",
            section.label()
        ))))
        .tab_index(0)
        .focus(focused)
        .hover(move |style| {
            style.bg(if active {
                palette().interactive_bg_active
            } else {
                palette().interactive_bg_hover
            })
        })
        .active(|style| style.bg(palette().interactive_bg_active))
        .on_click(cx.listener(move |app, _event, _window, cx| {
            app.section = section;
            app.layout.narrow_expanded = false;
            cx.notify();
        }))
        .on_key_down(
            cx.listener(move |app, event: &gpui::KeyDownEvent, _window, cx| {
                if matches!(event.keystroke.key.as_str(), "enter" | "return" | "space") {
                    app.section = section;
                    app.layout.narrow_expanded = false;
                    cx.notify();
                }
            }),
        )
        .child(icons::icon(
            section_icon_kind(section),
            16.,
            if active {
                p.label_primary
            } else {
                p.label_secondary
            },
        ))
        .child(
            div()
                .flex_1()
                .truncate()
                .text_size(px(type_size::BODY))
                .line_height(px(22.))
                .font_weight(if active {
                    FontWeight::MEDIUM
                } else {
                    FontWeight::NORMAL
                })
                .text_color(if active {
                    p.label_primary
                } else {
                    p.label_secondary
                })
                .child(section.label()),
        )
}

/// Navegador de sessões: busca, fixadas, recentes e arquivadas.
fn session_browser(app: &Playground, window: &Window, cx: &mut Context<Playground>) -> Div {
    let query = app.sidebar_search.trim().to_lowercase();
    let matches: Vec<&HostSession> = app
        .sessions
        .iter()
        .filter(|session| {
            query.is_empty()
                || session.title.to_lowercase().contains(&query)
                || session.model.to_lowercase().contains(&query)
                || session.id.to_lowercase().contains(&query)
        })
        .collect();

    let mut pinned = Vec::new();
    let mut recent = Vec::new();
    let mut archived = Vec::new();
    for session in matches {
        if app.layout.is_session_archived(&session.id) {
            archived.push(session);
        } else if app.layout.is_session_pinned(&session.id) {
            pinned.push(session);
        } else {
            recent.push(session);
        }
    }

    let list =
        if app.sessions.is_empty() {
            empty_note(if app.host_online {
                "Nenhuma sessão ainda. Crie uma para começar."
            } else {
                "Host local offline. Inicie `novidia serve` ou crie uma sessão ao enviar."
            })
        } else if pinned.is_empty() && recent.is_empty() && archived.is_empty() {
            empty_note("Nenhuma sessão corresponde à busca.")
        } else {
            let mut stack = div().flex().flex_col().gap(px(4.));
            let has_pinned = !pinned.is_empty();
            if has_pinned {
                stack = stack.child(nav_label("Fixadas")).child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(2.))
                        .children(pinned.into_iter().map(|s| session_item(app, s, false, cx))),
                );
            }
            if !recent.is_empty() {
                if has_pinned {
                    stack = stack.child(nav_label("Recentes"));
                }
                stack = stack.child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(2.))
                        .children(recent.into_iter().map(|s| session_item(app, s, false, cx))),
                );
            }
            if !archived.is_empty() {
                let arch_count = archived.len();
                let shown = app.layout.show_archived;
                stack = stack.child(
                    div()
                        .id("sidebar-toggle-archived")
                        .cursor_pointer()
                        .flex()
                        .items_center()
                        .justify_between()
                        .px(px(8.))
                        .py(px(4.))
                        .rounded(px(radius::SM))
                        .text_xs()
                        .text_color(palette().label_caption)
                        .hover(|style| style.bg(palette().interactive_bg_hover))
                        .on_click(cx.listener(|app, _event, _window, cx| {
                            app.layout.show_archived = !app.layout.show_archived;
                            app.layout.dirty = true;
                            cx.notify();
                        }))
                        .child(format!("Arquivadas ({})", arch_count))
                        .child(if shown { "▾" } else { "▸" }),
                );
                if shown {
                    stack =
                        stack.child(div().flex().flex_col().gap(px(2.)).children(
                            archived.into_iter().map(|s| session_item(app, s, true, cx)),
                        ));
                }
            }
            stack
        };

    div()
        .flex()
        .flex_col()
        .gap(px(6.))
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .pr(px(4.))
                .pt(px(4.))
                .child(
                    div()
                        .px(px(8.))
                        .text_size(px(11.))
                        .line_height(px(16.))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(palette().label_tertiary)
                        .child("SESSÕES"),
                )
                .when(!app.sessions.is_empty(), |this| {
                    let p = palette();
                    this.child(
                        div()
                            .flex()
                            .items_center()
                            .justify_center()
                            .min_w(px(22.))
                            .h(px(20.))
                            .px(px(6.))
                            .rounded(px(6.))
                            .bg(p.bg_layer_1)
                            .border_1()
                            .border_color(p.border_l2)
                            .font_family("monospace")
                            .text_size(px(11.))
                            .text_color(p.label_secondary)
                            .child(format!("{}", app.sessions.len())),
                    )
                }),
        )
        .child(search_field(app, window, cx))
        .child(list)
}

/// Mensagem discreta para lista vazia ou sem resultados.
fn empty_note(text: &str) -> Div {
    div()
        .px(px(8.))
        .py(px(8.))
        .text_size(px(type_size::CAPTION))
        .line_height(px(18.))
        .text_color(palette().label_caption)
        .child(text.to_string())
}

/// Campo de busca de sessões: 32px, raio 12, foco real via `FocusHandle`.
fn search_field(app: &Playground, window: &Window, cx: &mut Context<Playground>) -> Stateful<Div> {
    let focus = app.sidebar_search_focus.clone();
    let is_focused = focus.is_focused(window);
    let p = palette();

    let mut row = div()
        .id("sidebar-search")
        .min_w_0()
        .flex_none()
        .flex()
        .items_center()
        .gap(px(6.))
        .h(px(34.))
        .px(px(10.))
        .rounded(px(10.))
        .border_1()
        .border_color(if is_focused { p.border_l4 } else { p.border_l2 })
        .bg(p.bg_layer_1)
        .text_size(px(type_size::SECONDARY))
        .text_color(p.label_primary)
        .cursor_text()
        .tab_index(0)
        .track_focus(&focus)
        .on_click(cx.listener(|app, _event, window, _cx| {
            app.sidebar_search_focus.focus(window);
        }))
        .on_key_down(cx.listener(|app, event: &gpui::KeyDownEvent, window, cx| {
            match event.keystroke.key.as_str() {
                "backspace" => {
                    app.sidebar_search.pop();
                    cx.stop_propagation();
                    cx.notify();
                }
                "escape" => {
                    if !app.sidebar_search.is_empty() {
                        app.sidebar_search.clear();
                    } else {
                        window.blur();
                    }
                    cx.stop_propagation();
                    cx.notify();
                }
                _ => {
                    if let Some(character) = crate::ui::composer::key_to_char(event) {
                        app.sidebar_search.push(character);
                        cx.stop_propagation();
                        cx.notify();
                    }
                }
            }
        }))
        .child(icons::icon(
            IconKind::Search,
            14.,
            if is_focused {
                p.brand_primary
            } else {
                p.label_tertiary
            },
        ));

    let text_area = if app.sidebar_search.is_empty() {
        let mut placeholder = div()
            .flex_1()
            .min_w_0()
            .flex()
            .items_center()
            .text_color(p.label_caption);
        if is_focused {
            placeholder = placeholder.child(search_cursor());
        }
        placeholder.child("Buscar sessões…")
    } else {
        let mut value = div()
            .flex_1()
            .min_w_0()
            .flex()
            .items_center()
            .truncate()
            .child(app.sidebar_search.clone());
        if is_focused {
            value = value.child(search_cursor());
        }
        value
    };
    row = row.child(text_area);

    if !app.sidebar_search.is_empty() {
        row = row.child(
            div()
                .id("sidebar-search-clear")
                .cursor_pointer()
                .flex()
                .items_center()
                .justify_center()
                .size(px(18.))
                .rounded_full()
                .text_xs()
                .text_color(p.label_caption)
                .hover(|style| {
                    style
                        .bg(palette().interactive_bg_hover)
                        .text_color(palette().label_primary)
                })
                .active(|style| style.bg(palette().interactive_bg_active))
                .on_click(cx.listener(|app, _event, _window, cx| {
                    app.sidebar_search.clear();
                    cx.stop_propagation();
                    cx.notify();
                }))
                .child("×"),
        );
    } else if !is_focused {
        row = row.child(
            div()
                .text_size(px(11.))
                .text_color(p.label_caption)
                .child("Ctrl K"),
        );
    }

    row
}

fn search_cursor() -> impl IntoElement {
    div()
        .w(px(1.5))
        .h(px(14.))
        .mr(px(1.))
        .flex_none()
        .bg(palette().state_business_primary)
        .with_animation(
            "sidebar-search-cursor",
            Animation::new(DURATION_CURSOR)
                .repeat()
                .with_easing(ease_out_apple),
            |element, delta| {
                let breath = (delta * std::f32::consts::PI * 2.0).cos() * 0.5 + 0.5;
                element.opacity(0.2 + 0.8 * breath)
            },
        )
}

/// Row de uma sessão: altura controlada pela densidade, wash sutil no hover/ativo
/// e ações de fixar/arquivar reveladas no hover.
fn session_item(
    app: &Playground,
    session: &HostSession,
    archived: bool,
    cx: &mut Context<Playground>,
) -> Stateful<Div> {
    let active = app.active_session.as_deref() == Some(session.id.as_str())
        && app.section == Section::Conversation;
    let running = session.status == "running" || session.status == "busy";
    let pinned = app.layout.is_session_pinned(&session.id);
    let compact = app.layout.density == 1;
    let row_height = app.layout.session_row_height();
    let pad_y = match app.layout.density {
        1 => 5.0,
        2 => 9.0,
        _ => 7.0,
    };

    let id = session.id.clone();
    let id_key = session.id.clone();
    let id_pin = session.id.clone();
    let id_archive = session.id.clone();
    let p = palette();
    let title = if session.title.trim().is_empty() {
        "Nova sessão".to_string()
    } else {
        crate::ui::harness::short(&session.title, 28)
    };
    let meta = session_meta(session);
    let group_name: SharedString = format!("session-row-group-{}", session.id).into();

    let mut text_col = div()
        .flex_1()
        .min_w_0()
        .flex()
        .flex_col()
        .gap(px(2.))
        .child(
            div()
                .truncate()
                .text_size(px(type_size::BODY))
                .line_height(px(20.))
                .font_weight(if active {
                    FontWeight::SEMIBOLD
                } else {
                    FontWeight::NORMAL
                })
                .text_color(if active {
                    p.session_active_fg
                } else if archived {
                    p.label_caption
                } else {
                    p.label_primary
                })
                .child(title),
        );
    if !compact {
        text_col = text_col.child(
            div()
                .truncate()
                .text_size(px(type_size::CAPTION))
                .line_height(px(15.))
                .text_color(if active {
                    p.session_active_meta
                } else {
                    p.label_caption
                })
                .child(meta),
        );
    }

    div()
        .group(group_name.clone())
        .flex()
        .items_center()
        .gap(px(8.))
        .min_h(px(row_height))
        .flex_none()
        .px(px(10.))
        .py(px(pad_y))
        .rounded(px(radius::MD))
        .bg(if active {
            p.session_active_bg
        } else {
            Rgba {
                a: 0.,
                ..p.specific_sidebar_fill
            }
        })
        .cursor_pointer()
        .id(ElementId::from(SharedString::from(format!(
            "sidebar-session-{}",
            session.id
        ))))
        .tab_index(0)
        .focus(focused)
        .hover(move |style| {
            style.bg(if active {
                palette().session_active_hover
            } else {
                palette().interactive_bg_hover
            })
        })
        .active(|style| style.bg(palette().interactive_bg_active))
        .on_click(cx.listener(move |app, _event, _window, cx| {
            app.select_session(id.clone(), cx);
        }))
        .on_key_down(
            cx.listener(move |app, event: &gpui::KeyDownEvent, _window, cx| {
                if matches!(event.keystroke.key.as_str(), "enter" | "return" | "space") {
                    app.select_session(id_key.clone(), cx);
                }
            }),
        )
        .child(
            div()
                .flex()
                .items_center()
                .justify_center()
                .w(px(14.))
                .flex_none()
                .child(
                    div()
                        .size(px(if active { 7. } else { 6. }))
                        .rounded_full()
                        .bg(if active {
                            p.session_active_dot
                        } else if running {
                            p.state_success
                        } else {
                            p.label_primary
                        }),
                ),
        )
        .child(text_col)
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(2.))
                .flex_none()
                .opacity(if pinned { 1.0 } else { 0.0 })
                .group_hover(group_name.clone(), |style| style.opacity(1.0))
                .child(
                    div()
                        .id(SharedString::from(format!("sidebar-pin-{}", session.id)))
                        .cursor_pointer()
                        .flex()
                        .items_center()
                        .justify_center()
                        .size(px(20.))
                        .rounded(px(5.))
                        .text_size(px(11.))
                        .text_color(if active {
                            p.session_active_fg
                        } else if pinned {
                            p.brand_primary
                        } else {
                            p.label_caption
                        })
                        .hover(|style| {
                            style
                                .bg(palette().interactive_bg_hover)
                                .text_color(palette().label_primary)
                        })
                        .on_click(cx.listener(move |app, _event, _window, cx| {
                            cx.stop_propagation();
                            app.layout.toggle_pin_session(&id_pin);
                            cx.notify();
                        }))
                        .child(if pinned { "★" } else { "☆" }),
                )
                .child(
                    div()
                        .id(SharedString::from(format!(
                            "sidebar-archive-{}",
                            session.id
                        )))
                        .cursor_pointer()
                        .flex()
                        .items_center()
                        .justify_center()
                        .size(px(20.))
                        .rounded(px(5.))
                        .text_size(px(11.))
                        .text_color(if active {
                            p.session_active_fg
                        } else {
                            p.label_caption
                        })
                        .opacity(0.)
                        .group_hover(group_name, |style| style.opacity(1.))
                        .hover(|style| {
                            style
                                .bg(palette().interactive_bg_hover)
                                .text_color(palette().label_primary)
                        })
                        .on_click(cx.listener(move |app, _event, _window, cx| {
                            cx.stop_propagation();
                            app.layout.toggle_archive_session(&id_archive);
                            cx.notify();
                        }))
                        .child(if archived { "↺" } else { "⊟" }),
                ),
        )
}

/// Linha discreta de saúde do host local (permite reconectar/reiniciar com clique ou teclado).
fn backend_status_row(app: &Playground, cx: &mut Context<Playground>) -> Stateful<Div> {
    let p = palette();
    let (dot_color, action_label) = match &app.backend_state {
        BackendState::Connected { .. } => (p.state_success, "Reiniciar"),
        BackendState::Starting | BackendState::Attaching | BackendState::Reconnecting { .. } => {
            (p.state_warn, "Aguardar")
        }
        BackendState::Failed { .. } => (p.state_error, "Reconectar"),
    };
    div()
        .id("sidebar-backend-status")
        .cursor_pointer()
        .tab_index(0)
        .focus(focused)
        .flex()
        .items_center()
        .justify_between()
        .gap(px(8.))
        .h(px(30.))
        .px(px(10.))
        .rounded(px(radius::MD))
        .border_1()
        .border_color(Rgba {
            a: 0.,
            ..p.border_l2
        })
        .hover(|style| style.bg(palette().interactive_bg_hover))
        .active(|style| style.bg(palette().interactive_bg_active))
        .on_click(cx.listener(|app, _event, _window, cx| {
            app.reconnect_backend(cx);
        }))
        .on_key_down(cx.listener(|app, event: &gpui::KeyDownEvent, _window, cx| {
            if matches!(event.keystroke.key.as_str(), "enter" | "return" | "space") {
                app.reconnect_backend(cx);
            }
        }))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .min_w_0()
                .child(div().size(px(7.)).rounded(px(99.)).bg(dot_color))
                .child(
                    div()
                        .truncate()
                        .text_size(px(type_size::CAPTION))
                        .text_color(p.label_secondary)
                        .child(app.backend_state.label()),
                ),
        )
        .child(
            div()
                .text_size(px(11.))
                .text_color(p.label_tertiary)
                .child(action_label),
        )
}

/// Rodapé fixo com status do host, Atalhos (`Ctrl /`) e Configurações (`Ctrl ,`).
fn footer(app: &Playground, cx: &mut Context<Playground>) -> Div {
    let active = app.section == Section::Settings;
    let p = palette();
    div()
        .flex_none()
        .flex()
        .flex_col()
        .gap(px(2.))
        .pt(px(8.))
        .mt(px(4.))
        .border_t_1()
        .border_color(p.border_l2)
        .child(backend_status_row(app, cx))
        .child(
            div()
                .id("sidebar-shortcuts")
                .cursor_pointer()
                .flex()
                .items_center()
                .justify_between()
                .gap(px(8.))
                .h(px(36.))
                .px(px(10.))
                .rounded(px(radius::MD))
                .bg(if app.shortcuts_open {
                    p.sidebar_nav_item_active
                } else {
                    Rgba {
                        a: 0.,
                        ..p.specific_sidebar_fill
                    }
                })
                .hover(|style| style.bg(palette().interactive_bg_hover))
                .active(|style| style.bg(palette().interactive_bg_active))
                .on_click(cx.listener(|app, _event, window, cx| {
                    app.toggle_shortcuts_dialog(window, cx);
                }))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(12.))
                        .child(icons::icon(IconKind::Bolt, 15., p.label_secondary))
                        .child(
                            div()
                                .text_size(px(type_size::BODY))
                                .text_color(p.label_primary)
                                .child("Atalhos"),
                        ),
                )
                .child(
                    div()
                        .font_family("monospace")
                        .text_size(px(11.))
                        .text_color(p.label_tertiary)
                        .child("Ctrl /"),
                ),
        )
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap(px(8.))
                .h(px(FOOTER_HEIGHT))
                .flex_none()
                .px(px(10.))
                .rounded(px(radius::MD))
                .bg(if active {
                    p.sidebar_nav_item_active
                } else {
                    Rgba {
                        a: 0.,
                        ..p.specific_sidebar_fill
                    }
                })
                .cursor_pointer()
                .id("sidebar-settings")
                .tab_index(0)
                .focus(focused)
                .hover(move |style| {
                    style.bg(if active {
                        palette().interactive_bg_active
                    } else {
                        palette().interactive_bg_hover
                    })
                })
                .active(|style| style.bg(palette().interactive_bg_active))
                .on_click(cx.listener(|app, _event, _window, cx| {
                    app.section = Section::Settings;
                    app.layout.narrow_expanded = false;
                    cx.notify();
                }))
                .on_key_down(cx.listener(|app, event: &gpui::KeyDownEvent, _window, cx| {
                    if matches!(event.keystroke.key.as_str(), "enter" | "return" | "space") {
                        app.section = Section::Settings;
                        app.layout.narrow_expanded = false;
                        cx.notify();
                    }
                }))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(12.))
                        .min_w_0()
                        .child(icons::icon(
                            section_icon_kind(Section::Settings),
                            15.,
                            if active {
                                p.brand_primary
                            } else {
                                p.label_secondary
                            },
                        ))
                        .child(
                            div()
                                .truncate()
                                .text_size(px(type_size::BODY))
                                .line_height(px(22.))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(p.label_primary)
                                .child(Section::Settings.label()),
                        ),
                )
                .child(
                    div()
                        .font_family("monospace")
                        .text_size(px(11.))
                        .text_color(p.label_tertiary)
                        .child("Ctrl ,"),
                ),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_session(id: &str, model: &str, updated_at: &str) -> HostSession {
        HostSession {
            id: id.to_string(),
            title: "Sessão".to_string(),
            model: model.to_string(),
            status: "idle".to_string(),
            updated_at: updated_at.to_string(),
        }
    }

    #[test]
    fn session_meta_never_leaves_trailing_separator() {
        let bare = sample_session("fe5cf6cd-0f75-43b5", "", "");
        assert_eq!(session_meta(&bare), "Automático · fe5cf6cd");

        let with_model = sample_session("997f88f9", "thinkingmachines/inkling-2-small", "");
        assert_eq!(session_meta(&with_model), "inkling-2-small · 997f88f9");

        let with_time = sample_session("997f88f9", "openai/gpt-4o", "2026-12-05T20:43:08Z");
        assert_eq!(session_meta(&with_time), "gpt-4o · 20:43");
    }
}
