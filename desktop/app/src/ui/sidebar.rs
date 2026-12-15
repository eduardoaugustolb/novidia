//! Barra lateral do frame no padrão Obsidian Monochrome: top bar de 44px com
//! gravura da marca, navegação voltar/avançar e ações rápidas; botão full-width
//! de nova conversa; navegação principal (Automação, Plugins, Backend); pastas
//! colapsáveis de Projetos isoladas por `workdir`; e Configurações fixada no rodapé.

use std::collections::HashSet;
use std::time::{SystemTime, UNIX_EPOCH};

use gpui::prelude::*;
use gpui::{
    Animation, AnimationExt, AnyElement, Context, Corner, Div, ElementId, FontWeight, MouseButton,
    MouseDownEvent, ObjectFit, Rgba, SharedString, Stateful, StatefulInteractiveElement, Window,
    anchored, deferred, div, img, px,
};

use crate::app::{Playground, RightbarTab, Section};
use crate::backend::BackendState;
use crate::host::HostSession;
use crate::projects::normalize_workspace_path;
use crate::theme::{brand_image_source, palette, radius};
use crate::ui::icons::{self, IconKind};
use crate::ui::layout::{HEADER_H, RightbarMode};
use crate::ui::motion::{
    DURATION_BREATHE, DURATION_CURSOR, DURATION_POPOVER, ease_out_apple, shadow_popover,
};

/// Altura das rows de navegação.
const ROW_HEIGHT: f32 = 34.;
/// Altura do botão full-width "+ Nova conversa".
const NEW_SESSION_HEIGHT: f32 = 36.;
/// Altura do trigger de configurações no rodapé.
const FOOTER_HEIGHT: f32 = 36.;
/// Tamanho dos controles quadrados no trilho recolhido.
const RAIL_CONTROL_SIZE: f32 = 36.;
/// Largura do menu de contexto das sessões.
const SESSION_MENU_WIDTH: f32 = 176.;
/// Deslocamento vertical de entrada do menu de contexto.
const SESSION_MENU_LIFT: f32 = 4.;

/// Ícone vetorial que identifica cada painel na navegação.
fn section_icon_kind(section: Section) -> IconKind {
    match section {
        Section::Conversation => IconKind::Chat,
        Section::Proxy => IconKind::Layers,
        Section::Automation => IconKind::Bolt,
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

/// Converte um timestamp ISO-8601 (`YYYY-MM-DDTHH:MM:SSZ`) em idade relativa curta (`2m`, `3h`, `6d`).
pub fn format_relative_age(raw: &str) -> String {
    let now_secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    format_relative_age_at(raw, now_secs)
}

/// Versão determinística de [`format_relative_age`] para cálculo relativo a `now_secs`.
pub fn format_relative_age_at(raw: &str, now_secs: i64) -> String {
    let Some(ts) = parse_iso_utc_seconds(raw) else {
        return String::new();
    };
    let diff = (now_secs - ts).max(0);
    if diff < 60 {
        "agora".to_string()
    } else if diff < 3_600 {
        format!("{}m", diff / 60)
    } else if diff < 86_400 {
        format!("{}h", diff / 3_600)
    } else if diff < 86_400 * 30 {
        format!("{}d", diff / 86_400)
    } else if diff < 86_400 * 365 {
        format!("{}mo", diff / (86_400 * 30))
    } else {
        format!("{}a", diff / (86_400 * 365))
    }
}

fn parse_iso_utc_seconds(raw: &str) -> Option<i64> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Ok(epoch) = trimmed.parse::<i64>() {
        return Some(if epoch > 10_000_000_000 {
            epoch / 1000
        } else {
            epoch
        });
    }
    let (date_part, rest) = trimmed.split_once('T')?;
    let mut d_it = date_part.split('-');
    let year: i64 = d_it.next()?.parse().ok()?;
    let month: i64 = d_it.next()?.parse().ok()?;
    let day: i64 = d_it.next()?.parse().ok()?;
    let time_clean = rest
        .trim_end_matches('Z')
        .split(['.', '+', '-'])
        .next()
        .unwrap_or("");
    let mut t_it = time_clean.split(':');
    let hour: i64 = t_it.next().and_then(|s| s.parse().ok()).unwrap_or(0);
    let min: i64 = t_it.next().and_then(|s| s.parse().ok()).unwrap_or(0);
    let sec: i64 = t_it.next().and_then(|s| s.parse().ok()).unwrap_or(0);
    let days = days_from_civil(year, month, day)?;
    Some(days * 86_400 + hour * 3_600 + min * 60 + sec)
}

fn days_from_civil(year: i64, month: i64, day: i64) -> Option<i64> {
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }
    let y = year - if month <= 2 { 1 } else { 0 };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let m = month;
    let doy = (153 * (m + if m > 2 { -3 } else { 9 }) + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    Some(era * 146_097 + doe - 719_468)
}

/// Anel de foco discreto para os itens acionáveis da sidebar.
fn focused(style: gpui::StyleRefinement) -> gpui::StyleRefinement {
    style.border_color(palette().border_selected)
}

/// Barra lateral completa (`248px` padrão).
pub fn sidebar(app: &Playground, window: &Window, cx: &mut Context<Playground>) -> Div {
    let p = palette();
    div()
        .flex()
        .flex_col()
        .size_full()
        .bg(p.specific_sidebar_fill)
        .border_r_1()
        .border_color(p.border_l1)
        .child(top_bar(app, cx))
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(10.))
                .px(px(10.))
                .pt(px(8.))
                .pb(px(6.))
                .child(new_session_button(cx))
                .child(section_nav(app, cx)),
        )
        .child(
            div()
                .id("sidebar-scroll")
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .flex()
                .flex_col()
                .gap(px(8.))
                .px(px(10.))
                .py(px(6.))
                .child(projects_browser(app, window, cx)),
        )
        .child(footer(app, cx))
}

/// Barra superior da sidebar (`44px`): gravura da marca, recolher, voltar/avançar,
/// busca à esquerda; alternar painel, terminal e atalhos à direita.
fn top_bar(app: &Playground, cx: &mut Context<Playground>) -> Div {
    let p = palette();
    let is_drawer = app.layout.is_narrow();
    let can_back = app.can_go_back();
    let can_fwd = app.can_go_forward();

    let left = div()
        .flex()
        .items_center()
        .gap(px(2.))
        .child(
            crate::ui::widgets::icon_tooltip(
                div()
                    .id("sidebar-brand")
                    .cursor_pointer()
                    .flex()
                    .items_center()
                    .justify_center()
                    .size(px(28.))
                    .rounded(px(radius::SM))
                    .hover(|style| style.bg(palette().interactive_bg_hover))
                    .on_click(cx.listener(|app, _event, _window, cx| {
                        app.section = Section::Conversation;
                        app.active_session = None;
                        app.messages.clear();
                        app.live_text.clear();
                        app.tool_events.clear();
                        app.layout.narrow_expanded = false;
                        cx.notify();
                    }))
                    .child(
                        img(brand_image_source()).rounded(px(5.))
                            .size(px(20.))
                            .object_fit(ObjectFit::Contain),
                    ),
                "sidebar-brand",
                "Ir para o início",
                cx,
            ),
        )
        .child(top_icon_button(
            "sidebar-collapse-btn",
            "Recolher barra lateral",
            cx,
            true,
            cx.listener(|app, _event, _window, cx| {
                app.layout.toggle_sidebar();
                cx.notify();
            }),
            icons::icon(
                if is_drawer {
                    IconKind::Close
                } else {
                    IconKind::SidebarToggle
                },
                14.,
                p.label_secondary,
            ),
        ))
        .child(top_glyph_button(
            "sidebar-nav-back",
            "Voltar",
            cx,
            "‹",
            can_back,
            cx.listener(|app, _event, _window, cx| {
                app.go_back(cx);
            }),
        ))
        .child(top_glyph_button(
            "sidebar-nav-forward",
            "Avançar",
            cx,
            "›",
            can_fwd,
            cx.listener(|app, _event, _window, cx| {
                app.go_forward(cx);
            }),
        ))
        .child(top_icon_button(
            "sidebar-top-search",
            "Buscar conversas",
            cx,
            true,
            cx.listener(|app, _event, window, cx| {
                app.sidebar_search_focus.focus(window);
                cx.notify();
            }),
            icons::icon(IconKind::Search, 13.5, p.label_secondary),
        ));

    let right = div()
        .flex()
        .items_center()
        .gap(px(2.))
        .child(top_icon_button(
            "sidebar-top-rightbar",
            "Alternar painel direito",
            cx,
            true,
            cx.listener(|app, _event, _window, cx| {
                if app.layout.rightbar_shown {
                    app.layout.close_rightbar();
                } else {
                    app.layout.open_rightbar(RightbarMode::Normal);
                }
                cx.notify();
            }),
            icons::icon(
                IconKind::Layers,
                13.5,
                if app.layout.rightbar_shown {
                    p.label_primary
                } else {
                    p.label_secondary
                },
            ),
        ))
        .child(top_icon_button(
            "sidebar-top-terminal",
            "Abrir terminal",
            cx,
            true,
            cx.listener(|app, _event, window, cx| {
                app.rightbar_tab = RightbarTab::Terminal;
                app.layout.open_rightbar(RightbarMode::Normal);
                if app.terminal.is_none() {
                    app.start_terminal(cx);
                }
                app.terminal_focus.focus(window);
                cx.notify();
            }),
            icons::icon(
                IconKind::Terminal,
                13.5,
                if app.layout.rightbar_shown && app.rightbar_tab == RightbarTab::Terminal {
                    p.label_primary
                } else {
                    p.label_secondary
                },
            ),
        ))
        .child(top_glyph_button(
            "sidebar-top-more",
            "Atalhos de teclado",
            cx,
            "···",
            true,
            cx.listener(|app, _event, window, cx| {
                app.toggle_shortcuts_dialog(window, cx);
            }),
        ));

    div()
        .flex()
        .items_center()
        .justify_between()
        .h(px(HEADER_H))
        .flex_none()
        .px(px(10.))
        .border_b_1()
        .border_color(p.border_l1)
        .child(left)
        .child(right)
}

fn top_icon_button(
    id: &'static str,
    label: &'static str,
    cx: &Context<Playground>,
    enabled: bool,
    on_click: impl Fn(&gpui::ClickEvent, &mut Window, &mut gpui::App) + 'static,
    child: impl IntoElement,
) -> Stateful<Div> {
    let mut btn = div()
        .id(id)
        .flex()
        .items_center()
        .justify_center()
        .size(px(26.))
        .rounded(px(radius::SM))
        .child(child);
    if enabled {
        btn = btn
            .cursor_pointer()
            .hover(|style| style.bg(palette().interactive_bg_hover))
            .active(|style| style.bg(palette().interactive_bg_active))
            .on_click(on_click);
    } else {
        btn = btn.opacity(0.35);
    }
    crate::ui::widgets::icon_tooltip(btn, id, label, cx)
}

fn top_glyph_button(
    id: &'static str,
    label: &'static str,
    cx: &Context<Playground>,
    glyph: &'static str,
    enabled: bool,
    on_click: impl Fn(&gpui::ClickEvent, &mut Window, &mut gpui::App) + 'static,
) -> Stateful<Div> {
    let p = palette();
    top_icon_button(
        id,
        label,
        cx,
        enabled,
        on_click,
        div()
            .text_size(px(14.))
            .line_height(px(14.))
            .text_color(if enabled {
                p.label_secondary
            } else {
                p.label_caption
            })
            .child(glyph),
    )
}

/// Trilho compacto de ícones (56px) quando a sidebar está recolhida em telas médias/largas.
pub fn sidebar_rail(app: &Playground, cx: &mut Context<Playground>) -> Div {
    let p = palette();
    let main_sections: Vec<_> = [Section::Automation, Section::Plugins, Section::Proxy]
        .into_iter()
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
        .border_color(p.border_l1)
        .py(px(10.))
        .px(px(8.))
        .gap(px(8.))
        .child(
            crate::ui::widgets::icon_tooltip(
                div()
                    .id("rail-expand-brand")
                    .cursor_pointer()
                    .flex()
                    .items_center()
                    .justify_center()
                    .size(px(RAIL_CONTROL_SIZE))
                    .rounded(px(radius::MD))
                    .hover(|style| style.bg(palette().interactive_bg_hover))
                    .active(|style| style.bg(palette().interactive_bg_active))
                    .on_click(cx.listener(|app, _event, _window, cx| {
                        app.layout.toggle_sidebar();
                        cx.notify();
                    }))
                    .child(
                        img(brand_image_source()).rounded(px(5.))
                            .size(px(20.))
                            .object_fit(ObjectFit::Contain),
                    ),
                "rail-expand-brand",
                "Expandir barra lateral",
                cx,
            ),
        )
        .child(
            crate::ui::widgets::icon_tooltip(
                div()
                    .id("rail-new-session")
                    .cursor_pointer()
                    .flex()
                    .items_center()
                    .justify_center()
                    .size(px(RAIL_CONTROL_SIZE))
                    .rounded(px(radius::MD))
                    .bg(p.bg_layer_2)
                    .border_1()
                    .border_color(p.border_l2)
                    .hover(|style| style.bg(palette().bg_layer_3))
                    .active(|style| style.opacity(0.88))
                    .on_click(cx.listener(|app, _event, window, cx| {
                        app.create_session(cx);
                        app.focus.focus(window);
                    }))
                    .child(icons::icon(IconKind::Plus, 15., p.label_primary)),
                "rail-new-session",
                "Nova conversa",
                cx,
            ),
        )
        .child(div().w(px(24.)).h(px(1.)).bg(p.border_l1).my(px(2.)))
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
            crate::ui::widgets::icon_tooltip(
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
                "rail-expand-button",
                "Expandir barra lateral",
                cx,
            ),
        )
        .child(
            crate::ui::widgets::icon_tooltip(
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
                        app.navigate_section(Section::Settings, cx);
                    }))
                    .child(icons::icon(
                        section_icon_kind(Section::Settings),
                        15.,
                        if settings_active {
                            p.label_primary
                        } else {
                            p.label_tertiary
                        },
                    )),
                "rail-settings",
                "Configurações",
                cx,
            ),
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
            app.navigate_section(section, cx);
        }))
        .child(icons::icon(
            section_icon_kind(section),
            15.,
            if active {
                p.label_primary
            } else {
                p.label_tertiary
            },
        ))
}

/// Botão "+ Nova conversa" com borda discreta.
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
        .px(px(12.))
        .rounded(px(10.))
        .bg(p.button_elevated_fill)
        .border_1()
        .border_color(p.border_l2)
        .cursor_pointer()
        .tab_index(0)
        .focus(focused)
        .hover(move |style| style.bg(p.button_elevated_hover).border_color(palette().border_l3))
        .active(|style| style.bg(palette().interactive_bg_active))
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
                .gap(px(9.))
                .child(icons::icon(IconKind::Plus, 14., p.label_primary))
                .child(
                    div()
                        .text_size(px(13.))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(p.label_primary)
                        .child("Nova conversa"),
                ),
        )
        .child(
            div()
                .font_family("monospace")
                .text_size(px(10.5))
                .text_color(p.label_caption)
                .opacity(0.)
                .group_hover("new-session", |style| style.opacity(1.))
                .child("Ctrl N"),
        )
}

/// Navegação principal logo abaixo de Nova conversa: Automação, Plugins, Backend.
fn section_nav(app: &Playground, cx: &mut Context<Playground>) -> Div {
    let items = [Section::Automation, Section::Plugins, Section::Proxy]
        .into_iter()
        .map(|section| section_item(app, section, cx));

    div().flex().flex_col().gap(px(2.)).children(items)
}

/// Row de um painel global: 34px, raio 8, ícone vetorial 15px + rótulo, alinhamento flush.
fn section_item(app: &Playground, section: Section, cx: &mut Context<Playground>) -> Stateful<Div> {
    let active = app.section == section;
    let p = palette();
    div()
        .flex()
        .items_center()
        .gap(px(10.))
        .h(px(ROW_HEIGHT))
        .flex_none()
        .px(px(10.))
        .rounded(px(8.))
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
                palette().sidebar_nav_item_active
            } else {
                palette().interactive_bg_hover
            })
        })
        .active(|style| style.bg(palette().interactive_bg_active))
        .on_click(cx.listener(move |app, _event, _window, cx| {
            app.navigate_section(section, cx);
        }))
        .on_key_down(
            cx.listener(move |app, event: &gpui::KeyDownEvent, _window, cx| {
                if matches!(event.keystroke.key.as_str(), "enter" | "return" | "space") {
                    app.navigate_section(section, cx);
                }
            }),
        )
        .child(icons::icon(
            section_icon_kind(section),
            15.,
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
                .text_size(px(13.))
                .line_height(px(20.))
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

/// Navegador de projetos colapsáveis e suas sessões isoladas por workdir.
fn projects_browser(app: &Playground, window: &Window, cx: &mut Context<Playground>) -> Div {
    let p = palette();
    let query = app.sidebar_search.trim().to_lowercase();
    let is_searching = !query.is_empty() || app.sidebar_search_focus.is_focused(window);

    let mut root = div()
        .flex()
        .flex_col()
        .gap(px(6.))
        .pt(px(6.))
        .border_t_1()
        .border_color(p.border_l1)
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .px(px(10.))
                .pt(px(4.))
                .child(
                    div()
                        .text_size(px(11.5))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(p.label_tertiary)
                        .child("Projetos"),
                )
                .child(
                    crate::ui::widgets::icon_tooltip(
                        div()
                            .id("sidebar-add-project")
                            .cursor_pointer()
                            .flex()
                            .items_center()
                            .justify_center()
                            .size(px(22.))
                            .rounded(px(6.))
                            .text_color(p.label_tertiary)
                            .hover(|style| {
                                style
                                    .bg(palette().interactive_bg_hover)
                                    .text_color(palette().label_primary)
                            })
                            .on_click(cx.listener(|app, _event, window, cx| {
                                app.open_projects_dialog(window, cx);
                            }))
                            .child(icons::icon(IconKind::Plus, 13., p.label_tertiary)),
                        "sidebar-add-project",
                        "Adicionar projeto",
                        cx,
                    ),
                ),
        );

    if is_searching {
        root = root.child(search_field(app, window, cx));
    }

    let registered_paths: HashSet<std::path::PathBuf> = app
        .projects
        .projects
        .iter()
        .map(|proj| normalize_workspace_path(&proj.path.to_string_lossy()))
        .collect();

    let active_proj_id = app.projects.active_project_id.as_deref();

    if app.projects.projects.is_empty() {
        let active_ws = app.backend.workspace();
        let ws_name = app.active_project_name();
        let sessions = filter_sessions(app, app.sessions_for_workspace(&active_ws), &query);
        root = root.child(project_folder_block(
            app,
            "default-project",
            &ws_name,
            active_ws,
            true,
            true,
            sessions,
            window,
            cx,
        ));
    } else {
        for project in &app.projects.projects {
            let path_key = project.path.display().to_string();
            let expanded = !query.is_empty()
                || app.expanded_projects.contains(&project.id)
                || app.expanded_projects.contains(&path_key);
            let is_active_proj = active_proj_id == Some(project.id.as_str());
            let sessions = filter_sessions(app, app.sessions_for_workspace(&project.path), &query);

            if !query.is_empty() && sessions.is_empty() {
                continue;
            }

            root = root.child(project_folder_block(
                app,
                &project.id,
                &project.name,
                project.path.clone(),
                expanded,
                is_active_proj,
                sessions,
                window,
                cx,
            ));
        }
    }

    // Sessões legadas ou sem workspace correspondente a nenhum projeto registrado.
    let unassigned: Vec<&HostSession> = app
        .sessions
        .iter()
        .filter(|s| match s.workspace.as_deref() {
            Some(ws) if !ws.trim().is_empty() => {
                !registered_paths.contains(&normalize_workspace_path(ws))
                    && normalize_workspace_path(ws)
                        != normalize_workspace_path(&app.backend.workspace().to_string_lossy())
            }
            _ => true,
        })
        .collect();
    let unassigned_filtered = filter_sessions(app, unassigned, &query);
    if !unassigned_filtered.is_empty() {
        let expanded = !query.is_empty() || app.expanded_projects.contains("__unassigned__");
        root = root.child(unassigned_folder_block(
            app,
            expanded,
            unassigned_filtered,
            window,
            cx,
        ));
    }

    root
}

fn filter_sessions<'a>(
    app: &Playground,
    sessions: Vec<&'a HostSession>,
    query: &str,
) -> Vec<&'a HostSession> {
    let mut visible: Vec<&HostSession> = sessions
        .into_iter()
        .filter(|session| {
            let archived = session.archived || app.layout.is_session_archived(&session.id);
            if archived && !app.layout.show_archived && query.is_empty() {
                return false;
            }
            query.is_empty()
                || session.title.to_lowercase().contains(query)
                || session.model.to_lowercase().contains(query)
                || session.id.to_lowercase().contains(query)
        })
        .collect();

    visible.sort_by(|a, b| {
        let a_pin = a.pinned || app.layout.is_session_pinned(&a.id);
        let b_pin = b.pinned || app.layout.is_session_pinned(&b.id);
        b_pin
            .cmp(&a_pin)
            .then_with(|| b.updated_at.cmp(&a.updated_at))
    });
    visible
}

#[allow(clippy::too_many_arguments)]
fn project_folder_block(
    app: &Playground,
    project_id: &str,
    project_name: &str,
    project_path: std::path::PathBuf,
    expanded: bool,
    is_active: bool,
    sessions: Vec<&HostSession>,
    window: &Window,
    cx: &mut Context<Playground>,
) -> Div {
    let p = palette();
    let toggle_key = project_id.to_string();
    let new_chat_path = project_path;
    let group_name: SharedString = format!("sidebar-proj-group-{}", project_id).into();

    let folder_row = div()
        .id(SharedString::from(format!("sidebar-proj-{}", project_id)))
        .group(group_name.clone())
        .cursor_pointer()
        .flex()
        .items_center()
        .justify_between()
        .gap(px(6.))
        .h(px(30.))
        .px(px(8.))
        .rounded(px(8.))
        .hover(|style| style.bg(palette().interactive_bg_hover))
        .on_click(cx.listener(move |app, _event, _window, cx| {
            app.toggle_project_expanded(toggle_key.clone(), cx);
        }))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(6.))
                .min_w_0()
                .flex_1()
                .child(icons::icon(
                    if expanded {
                        IconKind::ChevronDown
                    } else {
                        IconKind::ChevronRight
                    },
                    11.,
                    p.label_caption,
                ))
                .child(icons::icon(
                    IconKind::Folder,
                    13.5,
                    if is_active {
                        p.label_primary
                    } else {
                        p.label_secondary
                    },
                ))
                .child(
                    div()
                        .truncate()
                        .text_size(px(13.))
                        .font_weight(if is_active {
                            FontWeight::MEDIUM
                        } else {
                            FontWeight::NORMAL
                        })
                        .text_color(if is_active {
                            p.label_primary
                        } else {
                            p.label_secondary
                        })
                        .child(project_name.to_string()),
                ),
        )
        .child(
            div()
                .id(SharedString::from(format!(
                    "sidebar-proj-new-{}",
                    project_id
                )))
                .cursor_pointer()
                .flex()
                .items_center()
                .justify_center()
                .size(px(20.))
                .rounded(px(5.))
                .opacity(0.)
                .group_hover(group_name, |style| style.opacity(1.))
                .hover(|style| style.bg(palette().interactive_bg_active))
                .on_click(cx.listener(move |app, _event, window, cx| {
                    cx.stop_propagation();
                    app.create_session_in_workspace(new_chat_path.clone(), cx);
                    app.focus.focus(window);
                }))
                .child(icons::icon(IconKind::Plus, 12., p.label_secondary)),
        );

    let mut block = div().flex().flex_col().gap(px(2.)).child(folder_row);
    if expanded {
        let mut children_col = div().flex().flex_col().gap(px(1.)).pl(px(12.));
        if sessions.is_empty() {
            children_col = children_col.child(
                div()
                    .px(px(10.))
                    .py(px(5.))
                    .text_size(px(11.5))
                    .text_color(p.label_caption)
                    .child("Sem conversas"),
            );
        } else {
            for session in sessions {
                children_col = children_col.child(session_item(app, session, window, cx));
            }
        }
        block = block.child(children_col);
    }
    block
}

fn unassigned_folder_block(
    app: &Playground,
    expanded: bool,
    sessions: Vec<&HostSession>,
    window: &Window,
    cx: &mut Context<Playground>,
) -> Div {
    let p = palette();
    let folder_row = div()
        .id("sidebar-proj-unassigned")
        .cursor_pointer()
        .flex()
        .items_center()
        .gap(px(6.))
        .h(px(28.))
        .px(px(8.))
        .rounded(px(8.))
        .hover(|style| style.bg(palette().interactive_bg_hover))
        .on_click(cx.listener(|app, _event, _window, cx| {
            app.toggle_project_expanded("__unassigned__".to_string(), cx);
        }))
        .child(icons::icon(
            if expanded {
                IconKind::ChevronDown
            } else {
                IconKind::ChevronRight
            },
            11.,
            p.label_caption,
        ))
        .child(
            div()
                .truncate()
                .text_size(px(12.))
                .text_color(p.label_caption)
                .child("Outras conversas"),
        );

    let mut block = div().flex().flex_col().gap(px(2.)).child(folder_row);
    if expanded {
        let mut children_col = div().flex().flex_col().gap(px(1.)).pl(px(12.));
        for session in sessions {
            children_col = children_col.child(session_item(app, session, window, cx));
        }
        block = block.child(children_col);
    }
    block
}

/// Campo de busca de sessões: 32px, raio 8, foco real via `FocusHandle`.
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
        .h(px(30.))
        .px(px(8.))
        .rounded(px(8.))
        .border_1()
        .border_color(if is_focused { p.border_l3 } else { p.border_l1 })
        .bg(p.bg_layer_1)
        .text_size(px(12.))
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
            13.,
            if is_focused {
                p.label_primary
            } else {
                p.label_caption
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
        placeholder.child("Filtrar conversas…")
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
            crate::ui::widgets::icon_tooltip(
                div()
                    .id("sidebar-search-clear")
                    .cursor_pointer()
                    .flex()
                    .items_center()
                    .justify_center()
                    .size(px(16.))
                    .rounded_full()
                    .text_xs()
                    .text_color(p.label_caption)
                    .hover(|style| style.text_color(palette().label_primary))
                    .on_click(cx.listener(|app, _event, _window, cx| {
                        app.sidebar_search.clear();
                        cx.stop_propagation();
                        cx.notify();
                    }))
                    .child("×"),
                "sidebar-search-clear",
                "Limpar busca",
                cx,
            ),
        );
    }

    row
}

fn search_cursor() -> impl IntoElement {
    div()
        .w(px(1.5))
        .h(px(13.))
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

/// Situação de uma conversa para o indicador da sidebar.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SessionAttention {
    /// Sem atividade em andamento.
    Idle,
    /// O agente está trabalhando.
    Running,
    /// O agente aguarda o usuário (permissão ou pergunta).
    Waiting,
}

/// Classifica a conversa: aguardando o usuário tem prioridade sobre execução.
pub(crate) fn session_attention(app: &Playground, session: &HostSession) -> SessionAttention {
    let id = session.id.as_str();
    let is_active = app.active_session.as_deref() == Some(id);
    let has_approval = (is_active && app.pending_approval.is_some())
        || app
            .approvals
            .as_ref()
            .is_some_and(|list| list.iter().any(|a| a.session_id.as_deref() == Some(id)));
    let has_question = app
        .questions
        .as_ref()
        .is_some_and(|list| list.iter().any(|q| q.session_id == id));
    classify_attention(
        &session.status,
        has_approval || has_question,
        is_active && app.sending,
    )
}

fn classify_attention(status: &str, waiting_on_user: bool, sending_now: bool) -> SessionAttention {
    if waiting_on_user || status == "waiting_approval" {
        SessionAttention::Waiting
    } else if status == "running" || status == "busy" || sending_now {
        SessionAttention::Running
    } else {
        SessionAttention::Idle
    }
}

/// Row de uma sessão dentro de sua pasta de projeto.
fn session_item(
    app: &Playground,
    session: &HostSession,
    _window: &Window,
    cx: &mut Context<Playground>,
) -> Stateful<Div> {
    let active = app.active_session.as_deref() == Some(session.id.as_str())
        && app.section == Section::Conversation;
    let attention = session_attention(app, session);
    let archived = session.archived || app.layout.is_session_archived(&session.id);
    let is_renaming = app.renaming_session_id.as_deref() == Some(session.id.as_str());
    let row_height = match app.layout.density {
        1 => 28.0,
        2 => 36.0,
        _ => 32.0,
    };

    let id = session.id.clone();
    let id_key = session.id.clone();
    let id_menu = session.id.clone();
    let id_more = session.id.clone();
    let p = palette();
    let raw_title = if session.title.trim().is_empty() {
        "Nova conversa".to_string()
    } else {
        session.title.clone()
    };
    let title = crate::ui::harness::short(&raw_title, 26);
    let age = format_relative_age(&session.updated_at);
    let group_name: SharedString = format!("session-row-group-{}", session.id).into();

    if is_renaming {
        let focus = app.rename_session_focus.clone();
        return div()
            .id(SharedString::from(format!(
                "sidebar-session-rename-{}",
                session.id
            )))
            .flex()
            .items_center()
            .gap(px(6.))
            .h(px(row_height))
            .px(px(8.))
            .rounded(px(8.))
            .bg(p.bg_layer_2)
            .border_1()
            .border_color(p.state_business_primary)
            .track_focus(&focus)
            .on_key_down(cx.listener(|app, event: &gpui::KeyDownEvent, _window, cx| {
                match event.keystroke.key.as_str() {
                    "enter" | "return" => {
                        app.commit_rename_session(cx);
                        cx.stop_propagation();
                    }
                    "escape" => {
                        app.cancel_rename_session(cx);
                        cx.stop_propagation();
                    }
                    "backspace" => {
                        app.rename_session_input.pop();
                        cx.stop_propagation();
                        cx.notify();
                    }
                    _ => {
                        if let Some(ch) = crate::ui::composer::key_to_char(event) {
                            app.rename_session_input.push(ch);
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
                    .text_size(px(12.5))
                    .text_color(p.label_primary)
                    .child(if app.rename_session_input.is_empty() {
                        "Novo título…".to_string()
                    } else {
                        app.rename_session_input.clone()
                    }),
            );
    }

    let mut row = div()
        .group(group_name.clone())
        .flex()
        .items_center()
        .gap(px(7.))
        .h(px(row_height))
        .flex_none()
        .px(px(8.))
        .rounded(px(8.))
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
        // Menu de contexto no clique-direito, ancorado ao ponto do cursor.
        .on_mouse_down(
            MouseButton::Right,
            cx.listener(move |app, event: &MouseDownEvent, _window, cx| {
                app.sidebar_menu = Some((id_menu.clone(), event.position));
                cx.notify();
            }),
        );

    row = row.child(session_indicator(&session.id, attention, active, app.reduced_motion, cx));

    row = row.child(
        div()
            .flex_1()
            .min_w_0()
            .flex()
            .items_center()
            .gap(px(5.))
            .truncate()
            .text_size(px(12.5))
            .font_weight(if active {
                FontWeight::MEDIUM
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
            .child(div().min_w_0().truncate().child(title)),
    );

    // Ações da sessão: um único botão "⋯" que abre o menu de contexto.
    // O botão permanece no layout (opacidade, não inserção) para não
    // deslocar a linha quando aparece.
    let actions = div()
        .flex()
        .items_center()
        .flex_none()
        .opacity(0.)
        .group_hover(group_name.clone(), |style| style.opacity(1.0))
        .when(active, |this| this.opacity(1.))
        .child(row_mini_action(
            SharedString::from(format!("sidebar-more-{}", session.id)),
            cx,
            p.label_caption,
            cx.listener(
                move |app,
                      event: &gpui::ClickEvent,
                      _window: &mut Window,
                      cx: &mut Context<Playground>| {
                    cx.stop_propagation();
                    app.sidebar_menu = Some((id_more.clone(), event.position()));
                    cx.notify();
                },
            ),
        ));

    row.child(
        div()
            .flex()
            .items_center()
            .gap(px(4.))
            .flex_none()
            .child(actions)
            .when(!age.is_empty(), |this| {
                this.child(
                    div()
                        .text_size(px(11.))
                        .text_color(p.label_caption)
                        .child(age),
                )
            }),
    )
}

fn row_mini_action(
    id: SharedString,
    cx: &Context<Playground>,
    fg: Rgba,
    on_click: impl Fn(&gpui::ClickEvent, &mut Window, &mut gpui::App) + 'static,
) -> Stateful<Div> {
    crate::ui::widgets::icon_tooltip(
        div()
            .id(id.clone())
            .cursor_pointer()
            .flex()
            .items_center()
            .justify_center()
            .size(px(18.))
            .rounded(px(4.))
            .text_size(px(10.5))
            .text_color(fg)
            .hover(|style| {
                style
                    .bg(palette().interactive_bg_active)
                    .text_color(palette().label_primary)
            })
            .on_click(on_click)
            .child(icons::icon(IconKind::Ellipsis, 13., fg)),
        id,
        "Opções da conversa",
        cx,
    )
}

fn session_indicator(
    session_id: &str,
    attention: SessionAttention,
    active: bool,
    reduced_motion: bool,
    cx: &Context<Playground>,
) -> Stateful<Div> {
    let p = palette();
    let id = SharedString::from(format!("session-indicator-{session_id}"));
    let slot = div()
        .id(id.clone())
        .w(px(16.))
        .h(px(18.))
        .flex_none()
        .flex()
        .items_center()
        .justify_center();
    let (badge, label) = match attention {
        SessionAttention::Idle => {
            return slot.when(active, |slot| {
                slot.child(div().size(px(5.)).rounded_full().bg(p.session_active_dot))
            });
        }
        SessionAttention::Running => (typing_pulse(session_id, reduced_motion), "Agente em atividade"),
        SessionAttention::Waiting => (
            div().flex().items_center().justify_center().size(px(14.))
                .border_1().border_color(p.state_warn).rounded_full()
                .bg(p.approval_amber_wash).text_size(px(10.)).line_height(px(12.))
                .font_weight(FontWeight::BOLD).text_color(p.state_warn).child("!"),
            "Aguardando sua ação",
        ),
    };
    let badge = if reduced_motion {
        badge.into_any_element()
    } else {
        badge.with_animation(
            SharedString::from(format!("{id}-{attention:?}")),
            Animation::new(DURATION_POPOVER).with_easing(ease_out_apple),
            |badge, progress| badge.opacity(0.35 + 0.65 * progress),
        ).into_any_element()
    };
    crate::ui::widgets::icon_tooltip(slot.child(badge), id, label, cx)
}

/// Pulso de "digitando" (três pontos) exibido ao lado do nome enquanto a
/// sessão tem uma resposta em andamento. Ciclo lento e calmo; com movimento
/// reduzido, renderiza pontos estáticos.
fn typing_pulse(session_id: &str, reduced_motion: bool) -> Div {
    let p = palette();
    let mut container = div().flex().items_center().flex_none().gap(px(2.));
    for i in 0..3 {
        let dot = div()
            .size(px(3.))
            .flex_none()
            .rounded_full()
            .bg(p.state_business_primary);
        let dot: AnyElement = if reduced_motion {
            dot.opacity(0.55).into_any_element()
        } else {
            dot.with_animation(
                SharedString::from(format!("sidebar-typing-{session_id}-{i}")),
                Animation::new(DURATION_BREATHE).repeat(),
                move |element, delta| {
                    let phase = (delta + i as f32 / 3.0).fract();
                    let breath = (phase * std::f32::consts::PI * 2.0).sin() * 0.5 + 0.5;
                    element.opacity(0.25 + 0.65 * breath)
                },
            )
            .into_any_element()
        };
        container = container.child(dot);
    }
    container
}

/// Menu de contexto das sessões (aberto pelo "⋯" ou clique-direito),
/// ancorado ao ponto de abertura. Não rouba foco: nenhum elemento é focado,
/// então o composer mantém o foco do teclado.
pub(super) fn session_context_menu(app: &Playground, cx: &mut Context<Playground>) -> Div {
    let Some((_, origin)) = app.sidebar_menu.clone() else {
        return div();
    };
    let menu = build_session_menu(app, cx);
    let menu: AnyElement = if app.reduced_motion {
        menu.into_any_element()
    } else {
        // A entrada acompanha a posição do botão ou do ponteiro.
        menu.with_animation(
            "session-menu-in",
            Animation::new(DURATION_POPOVER).with_easing(ease_out_apple),
            |element, delta| {
                element
                    .opacity(delta)
                    .top(px(SESSION_MENU_LIFT * (1. - delta)))
            },
        )
        .into_any_element()
    };
    div().child(deferred(
        div()
            .absolute()
            .inset_0()
            // Camada de clique-para-fora: fecha o menu sem roubar foco.
            .child(
                div()
                    .id("session-menu-backdrop")
                    .absolute()
                    .inset_0()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|app, _event, _window, cx| {
                            app.sidebar_menu = None;
                            cx.notify();
                        }),
                    ),
            )
            .child(
                anchored()
                    .anchor(Corner::TopLeft)
                    .position(origin)
                    .child(menu),
            ),
    ))
}

/// Itens do menu de contexto de uma sessão (fixar, renomear, arquivar,
/// excluir), reaproveitando as mesmas ações dos antigos botões inline.
fn build_session_menu(app: &Playground, cx: &mut Context<Playground>) -> Stateful<Div> {
    let p = palette();
    let Some(session) = app
        .sessions
        .iter()
        .find(|s| Some(&s.id) == app.sidebar_menu.as_ref().map(|(id, _)| id))
    else {
        return div().id("session-context-menu-empty");
    };
    let session = session.clone();
    let pinned = session.pinned || app.layout.is_session_pinned(&session.id);
    let archived = session.archived || app.layout.is_session_archived(&session.id);
    let id = session.id.clone();
    let id_pin = id.clone();
    let id_rename = id.clone();
    let id_archive = id.clone();
    let id_delete = id.clone();

    let item = |item_id: &'static str, icon: IconKind, label: &'static str, fg: Rgba| {
        div()
            .id(SharedString::from(format!(
                "session-menu-{item_id}-{}",
                session.id
            )))
            .cursor_pointer()
            .flex()
            .items_center()
            .gap(px(8.))
            .px(px(10.))
            .py(px(5.))
            .rounded(px(6.))
            .text_size(px(12.))
            .text_color(fg)
            .hover(move |style| {
                style
                    .bg(palette().interactive_bg_hover)
                    .text_color(palette().label_primary)
            })
            .child(icons::icon(icon, 12., fg))
            .child(label)
    };

    let menu = div()
        .id(SharedString::from(format!(
            "session-context-menu-{}",
            session.id
        )))
        .occlude()
        .relative()
        .w(px(SESSION_MENU_WIDTH))
        .flex()
        .flex_col()
        .gap(px(1.))
        .py(px(4.))
        .px(px(4.))
        .bg(p.bg_layer_2)
        .border_1()
        .border_color(p.border_l1)
        .rounded(px(10.))
        .shadow(shadow_popover())
        .overflow_hidden()
        .child(
            item(
                "pin",
                IconKind::Pin,
                if pinned { "Desafixar" } else { "Fixar" },
                p.label_primary,
            )
            .on_click(cx.listener(move |app, _event, _window, cx| {
                app.sidebar_menu = None;
                app.layout.toggle_pin_session(&id_pin);
                app.pin_session(id_pin.clone(), !pinned, cx);
            })),
        )
        .child(
            item("rename", IconKind::Edit, "Renomear", p.label_primary).on_click(cx.listener(
                move |app, _event, window, cx| {
                    app.sidebar_menu = None;
                    let title = app
                        .sessions
                        .iter()
                        .find(|s| s.id == id_rename)
                        .map(|s| s.title.clone())
                        .unwrap_or_default();
                    app.start_rename_session(id_rename.clone(), title, window, cx);
                },
            )),
        )
        .child(
            item(
                "archive",
                IconKind::Archive,
                if archived { "Restaurar" } else { "Arquivar" },
                p.label_primary,
            )
            .on_click(cx.listener(move |app, _event, _window, cx| {
                app.sidebar_menu = None;
                app.layout.toggle_archive_session(&id_archive);
                app.archive_session(id_archive.clone(), !archived, cx);
            })),
        )
        .child(
            item("delete", IconKind::Trash, "Excluir", p.state_error).on_click(cx.listener(
                move |app, _event, _window, cx| {
                    app.sidebar_menu = None;
                    app.delete_session(id_delete.clone(), cx);
                },
            )),
        );
    menu
}

/// Linha discreta de saúde do host local.
fn backend_status_row(app: &Playground, cx: &mut Context<Playground>) -> Stateful<Div> {
    let p = palette();
    let (dot_color, action_label) = match &app.backend_state {
        BackendState::Connected { .. } => (p.state_success, ""),
        BackendState::Starting | BackendState::Attaching | BackendState::Reconnecting { .. } => {
            (p.state_warn, "Aguardando")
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
        .h(px(28.))
        .px(px(10.))
        .rounded(px(8.))
        .hover(|style| style.bg(palette().interactive_bg_hover))
        .on_click(cx.listener(|app, _event, _window, cx| {
            app.reconnect_backend(cx);
        }))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .min_w_0()
                .child(div().size(px(6.)).rounded_full().bg(dot_color))
                .child(
                    div()
                        .truncate()
                        .text_size(px(11.5))
                        .text_color(p.label_caption)
                        .child(app.backend_state.label()),
                ),
        )
        .when(!action_label.is_empty(), |this| {
            this.child(
                div()
                    .text_size(px(10.5))
                    .text_color(p.label_tertiary)
                    .child(action_label),
            )
        })
}

/// Rodapé fixo: status discreto do backend e Configurações alinhada ao fundo.
fn footer(app: &Playground, cx: &mut Context<Playground>) -> Div {
    let active = app.section == Section::Settings;
    let p = palette();
    div()
        .flex_none()
        .flex()
        .flex_col()
        .gap(px(2.))
        .px(px(10.))
        .py(px(8.))
        .border_t_1()
        .border_color(p.border_l1)
        .child(backend_status_row(app, cx))
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap(px(8.))
                .h(px(FOOTER_HEIGHT))
                .flex_none()
                .px(px(10.))
                .rounded(px(8.))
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
                        palette().sidebar_nav_item_active
                    } else {
                        palette().interactive_bg_hover
                    })
                })
                .active(|style| style.bg(palette().interactive_bg_active))
                .on_click(cx.listener(|app, _event, _window, cx| {
                    app.navigate_section(Section::Settings, cx);
                }))
                .on_key_down(cx.listener(|app, event: &gpui::KeyDownEvent, _window, cx| {
                    if matches!(event.keystroke.key.as_str(), "enter" | "return" | "space") {
                        app.navigate_section(Section::Settings, cx);
                    }
                }))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(10.))
                        .min_w_0()
                        .child(icons::icon(
                            section_icon_kind(Section::Settings),
                            15.,
                            if active {
                                p.label_primary
                            } else {
                                p.label_secondary
                            },
                        ))
                        .child(
                            div()
                                .truncate()
                                .text_size(px(13.))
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
                                .child(Section::Settings.label()),
                        ),
                )
                .child(
                    div()
                        .font_family("monospace")
                        .text_size(px(10.5))
                        .text_color(p.label_caption)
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
            ..Default::default()
        }
    }

    #[test]
    fn attention_prioritizes_waiting_over_running() {
        assert_eq!(classify_attention("idle", false, false), SessionAttention::Idle);
        assert_eq!(classify_attention("running", false, false), SessionAttention::Running);
        assert_eq!(classify_attention("idle", false, true), SessionAttention::Running);
        assert_eq!(
            classify_attention("waiting_approval", false, false),
            SessionAttention::Waiting
        );
        assert_eq!(classify_attention("running", true, true), SessionAttention::Waiting);
    }

    #[test]
    fn session_meta_never_leaves_trailing_separator() {
        let bare = sample_session("fe5cf6cd-0f75-43b5", "", "");
        assert_eq!(session_meta(&bare), "Automático · fe5cf6cd");

        let with_model = sample_session("997f88f9", "thinkingmachines/inkling-2-mini", "");
        assert_eq!(session_meta(&with_model), "inkling-2-mini · 997f88f9");

        let with_time = sample_session("997f88f9", "openai/gpt-4o", "2026-12-05T20:43:08Z");
        assert_eq!(session_meta(&with_time), "gpt-4o · 20:43");
    }

    #[test]
    fn relative_age_formats_minutes_hours_and_days() {
        let now = parse_iso_utc_seconds("2026-12-08T12:00:00Z").unwrap();
        assert_eq!(format_relative_age_at("2026-12-08T11:59:30Z", now), "agora");
        assert_eq!(format_relative_age_at("2026-12-08T11:55:00Z", now), "5m");
        assert_eq!(format_relative_age_at("2026-12-08T09:00:00Z", now), "3h");
        assert_eq!(format_relative_age_at("2026-12-02T12:00:00Z", now), "6d");
    }
}
