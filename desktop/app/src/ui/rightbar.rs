//! Painel direito (dock) do frame: barra única estilo DockKit com abas
//! registradas no topo (13px, barra inferior azul de 2px na aba ativa), modo
//! tela cheia, fechamento do painel e conteúdo acoplado (Arquivos, Terminal,
//! Plano, Aprovações e Entregáveis).

use gpui::prelude::*;
use gpui::{ClipboardItem, Context, Div, SharedString, StatefulInteractiveElement, Window, div, px};

use crate::app::{Playground, RightbarTab};
use crate::theme::{palette, radius, type_size};
use crate::ui::layout::{CARD_PAD, HEADER_H, RightbarMode};
use crate::ui::widgets::{Tone, badge};

/// Paleta ativa (respeita a troca de tema em runtime).
fn pal() -> &'static crate::theme::Palette {
    palette()
}

/// Painel direito completo: barra única DockKit (abas + ações) e corpo rolável.
pub fn rightbar(app: &Playground, window: &Window, cx: &mut Context<Playground>) -> Div {
    let body = if app.rightbar_tab == RightbarTab::Terminal {
        div()
            .id("rightbar-terminal-body")
            .flex_1()
            .min_h_0()
            .p(px(CARD_PAD))
            .child(tab_content(app, window, cx))
    } else {
        div()
            .id("rightbar-scroll-body")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .p(px(CARD_PAD))
            .child(tab_content(app, window, cx))
    };

    div()
        .flex()
        .flex_col()
        .size_full()
        .min_h_0()
        .bg(pal().bg_base)
        .child(dock_bar(app, cx))
        .child(body)
}

/// Barra única DockKit de 44px: abas roláveis à esquerda e ações Tela cheia / Fechar à direita.
fn dock_bar(app: &Playground, cx: &mut Context<Playground>) -> Div {
    let active = app.rightbar_tab;
    let fullscreen = app.layout.rightbar_fullscreen;
    let pending_count = usize::from(app.pending_approval.is_some())
        + app.approvals.as_ref().map(|v| v.len()).unwrap_or(0)
        + app.questions.as_ref().map(|v| v.len()).unwrap_or(0);

    let tabs = div()
        .id("rightbar-tab-strip")
        .flex_1()
        .min_w_0()
        .flex()
        .items_center()
        .gap(px(2.))
        .overflow_x_scroll()
        .children(RightbarTab::ALL.map(|tab| {
            let is_active = tab == active;
            let show_dot = tab == RightbarTab::Approvals && pending_count > 0;
            div()
                .flex()
                .items_center()
                .gap(px(5.))
                .flex_none()
                .h(px(36.))
                .px(px(10.))
                .rounded_t(px(radius::SM))
                .whitespace_nowrap()
                .text_size(px(type_size::TABS))
                .line_height(px(16.))
                .font_weight(if is_active {
                    gpui::FontWeight::SEMIBOLD
                } else {
                    gpui::FontWeight::MEDIUM
                })
                .text_color(if is_active {
                    pal().label_primary
                } else {
                    pal().label_tertiary
                })
                .border_b_2()
                .border_color(if is_active {
                    pal().state_business_primary
                } else {
                    crate::theme::transparent(0x00000000)
                })
                .cursor_pointer()
                .id(SharedString::from(format!("rightbar-tab-{:?}", tab)))
                .hover(|style| {
                    style
                        .bg(pal().interactive_bg_hover)
                        .text_color(pal().label_primary)
                })
                .active(|style| style.bg(pal().interactive_bg_active))
                .on_click(cx.listener(move |app, _event, window, cx| {
                    app.rightbar_tab = tab;
                    if tab == RightbarTab::Files && !app.workspace_files_loaded && app.host_online {
                        app.load_workspace_dir(None, cx);
                    } else if tab == RightbarTab::Terminal {
                        if app.terminal.is_none() {
                            app.start_terminal(cx);
                        }
                        app.terminal_focus.focus(window);
                    }
                    cx.notify();
                }))
                .child(tab_icon(tab))
                .child(tab.label())
                .when(show_dot, |this| {
                    this.child(div().size(px(6.)).rounded_full().bg(pal().approval_amber))
                })
        }));

    let controls = div()
        .flex()
        .items_center()
        .gap(px(4.))
        .flex_none()
        .child(dock_icon_button(
            "rightbar-fullscreen-btn",
            if fullscreen {
                "Sair da tela cheia"
            } else {
                "Expandir painel direito"
            },
            cx,
            if fullscreen { "⤡" } else { "⤢" },
            cx.listener(|app, _event, _window, cx| {
                let mode = if app.layout.rightbar_fullscreen {
                    RightbarMode::Normal
                } else {
                    RightbarMode::Fullscreen
                };
                app.layout.open_rightbar(mode);
                cx.notify();
            }),
        ))
        .child(dock_icon_button(
            "rightbar-close-btn",
            "Fechar painel direito",
            cx,
            "×",
            cx.listener(|app, _event, _window, cx| {
                app.layout.close_rightbar();
                cx.notify();
            }),
        ));

    div()
        .flex()
        .items_center()
        .justify_between()
        .gap(px(8.))
        .h(px(HEADER_H))
        .px(px(12.))
        .pt(px(4.))
        .border_b_1()
        .border_color(pal().border_l1)
        .child(tabs)
        .child(controls)
}

fn dock_icon_button(
    id: &'static str,
    label: &'static str,
    cx: &Context<Playground>,
    glyph: &'static str,
    on_click: impl Fn(&gpui::ClickEvent, &mut Window, &mut gpui::App) + 'static,
) -> gpui::Stateful<Div> {
    crate::ui::widgets::icon_tooltip(
        div()
            .id(id)
            .cursor_pointer()
            .flex()
            .items_center()
            .justify_center()
            .size(px(28.))
            .rounded(px(radius::SM))
            .text_size(px(13.))
            .text_color(pal().label_tertiary)
            .hover(|style| {
                style
                    .bg(pal().interactive_bg_hover)
                    .text_color(pal().label_primary)
            })
            .active(|style| style.bg(pal().interactive_bg_active))
            .on_click(on_click)
            .child(glyph),
        id,
        label,
        cx,
    )
}

/// Ícone textual da aba.
fn tab_icon(tab: RightbarTab) -> &'static str {
    match tab {
        RightbarTab::Files => "▤",
        RightbarTab::Terminal => "❯",
        RightbarTab::Plan => "◎",
        RightbarTab::Approvals => "⚑",
        RightbarTab::Deliverables => "⇥",
    }
}

/// Conteúdo da aba ativa com transição suave entre abas.
fn tab_content(
    app: &Playground,
    window: &Window,
    cx: &mut Context<Playground>,
) -> gpui::AnyElement {
    use gpui::{Animation, AnimationExt};
    let tab_key = app.rightbar_tab as usize;
    let content = match app.rightbar_tab {
        RightbarTab::Files => crate::ui::files::render(app, window, cx),
        RightbarTab::Terminal => terminal(app, window, cx),
        RightbarTab::Plan => crate::ui::plan::render(app, cx),
        RightbarTab::Approvals => crate::ui::approvals::render(app, cx),
        RightbarTab::Deliverables => crate::ui::deliverables::render(app, cx),
    };
    content
        .with_animation(
            ("rightbar-tab-enter", tab_key),
            Animation::new(crate::ui::motion::DURATION_FAST)
                .with_easing(crate::ui::motion::ease_out_emil),
            |el, delta| el.opacity(delta),
        )
        .into_any_element()
}

/// Badge de estado do terminal na aba do dock.
fn terminal_status(app: &Playground) -> Div {
    if app.terminal_running {
        badge("Em execução", Tone::Ready)
    } else if app.terminal.is_some() {
        badge("Encerrado", Tone::Muted)
    } else {
        badge("Parado", Tone::Muted)
    }
}

/// Renderiza uma linha do terminal com o cursor posicionado exatamente na coluna `cursor_col`.
fn render_terminal_line_with_cursor(line: &str, cursor_col: usize) -> Div {
    let p = pal();
    let chars: Vec<char> = line.chars().collect();
    let before: String = if cursor_col <= chars.len() {
        chars[..cursor_col].iter().collect()
    } else {
        let mut s: String = chars.iter().collect();
        for _ in 0..(cursor_col - chars.len()) {
            s.push(' ');
        }
        s
    };
    let cursor_ch = chars.get(cursor_col).copied().unwrap_or(' ');
    let after: String = if cursor_col + 1 < chars.len() {
        chars[cursor_col + 1..].iter().collect()
    } else {
        String::new()
    };

    div()
        .flex()
        .items_center()
        .min_h(px(18.))
        .when(!before.is_empty(), |this| {
            this.child(div().whitespace_nowrap().child(before))
        })
        .child(
            div()
                .whitespace_nowrap()
                .bg(p.brand_primary)
                .text_color(p.label_on_color)
                .rounded(px(2.))
                .child(cursor_ch.to_string()),
        )
        .when(!after.is_empty(), |this| {
            this.child(div().whitespace_nowrap().child(after))
        })
}

/// Terminal interativo real na aba do dock: PTY acoplado ao workspace,
/// entrada direta de teclado na tela e barra superior de shell.
fn terminal(app: &Playground, window: &Window, cx: &mut Context<Playground>) -> Div {
    let p = pal();
    let has_handle = app.terminal.is_some();
    let running = app.terminal_running;
    let focused = app.terminal_focus.is_focused(window);
    let workspace_label = app.active_workspace_display();
    let copy_output = app.terminal_lines.join("\n");

    let chrome_bar = div()
        .flex()
        .items_center()
        .justify_between()
        .gap(px(8.))
        .px(px(12.))
        .py(px(8.))
        .border_b_1()
        .border_color(p.border_l2)
        .bg(p.bg_layer_2)
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .min_w_0()
                .flex_1()
                .child(div().size(px(8.)).rounded_full().flex_none().bg(if running {
                    p.state_success
                } else {
                    p.label_tertiary
                }))
                .child(
                    div()
                        .font_family("monospace")
                        .text_xs()
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_color(p.label_primary)
                        .child("bash"),
                )
                .child(
                    div()
                        .truncate()
                        .text_xs()
                        .text_color(p.label_caption)
                        .child(workspace_label),
                ),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(4.))
                .flex_none()
                .when(running, |this| {
                    this.child(terminal_action_pill(
                        "terminal-interrupt-btn",
                        "Ctrl+C",
                        cx.listener(|app, _event, window, cx| {
                            app.interrupt_terminal(cx);
                            app.terminal_focus.focus(window);
                        }),
                    ))
                })
                .when(!app.terminal_lines.is_empty(), |this| {
                    this.child(terminal_action_pill(
                        "terminal-copy-btn",
                        "Copiar",
                        cx.listener(move |app, _event, _window, cx| {
                            cx.write_to_clipboard(ClipboardItem::new_string(copy_output.clone()));
                            app.notify_toast("Saída do terminal copiada.", cx);
                        }),
                    ))
                })
                .when(has_handle, |this| {
                    this.child(terminal_action_pill(
                        "terminal-clear-btn",
                        "Limpar",
                        cx.listener(|app, _event, window, cx| {
                            app.clear_terminal(cx);
                            app.terminal_focus.focus(window);
                        }),
                    ))
                })
                .child(terminal_action_pill(
                    "terminal-restart-btn",
                    if has_handle { "Reiniciar" } else { "Iniciar" },
                    cx.listener(move |app, _event, window, cx| {
                        if has_handle {
                            app.restart_terminal(cx);
                        } else {
                            app.start_terminal(cx);
                        }
                        app.terminal_focus.focus(window);
                    }),
                )),
        );

    let line_count = app.terminal_lines.len();
    let screen_rows = app.terminal_size.0.max(1) as usize;
    let cursor_row = app.terminal_cursor.0;
    let cursor_col = app.terminal_cursor.1;
    let cursor_line_idx = if line_count <= screen_rows {
        cursor_row
    } else {
        line_count.saturating_sub(screen_rows) + cursor_row
    };
    let show_cursor = focused && app.terminal_cursor_visible && running;

    let screen_body: Div = if !has_handle && line_count == 0 {
        div()
            .flex()
            .flex_col()
            .items_start()
            .gap(px(6.))
            .text_color(p.label_caption)
            .child("Terminal local pronto para iniciar no workspace ativo.")
            .child("Clique aqui ou pressione qualquer tecla para abrir o shell.")
    } else {
        let total_rows = if show_cursor {
            line_count.max(cursor_line_idx + 1)
        } else {
            line_count.max(1)
        };
        let mut rows = div().flex().flex_col().gap(px(1.));
        for idx in 0..total_rows {
            let line = app
                .terminal_lines
                .get(idx)
                .map(String::as_str)
                .unwrap_or("");
            let row = if show_cursor && idx == cursor_line_idx {
                render_terminal_line_with_cursor(line, cursor_col)
            } else {
                div().min_h(px(18.)).child(if line.is_empty() {
                    " ".to_string()
                } else {
                    line.to_string()
                })
            };
            rows = rows.child(row);
        }
        rows
    };

    let screen = div()
        .id("rightbar-terminal-screen")
        .flex_1()
        .min_h_0()
        .overflow_y_scroll()
        .track_scroll(&app.terminal_scroll)
        .px(px(12.))
        .py(px(10.))
        .bg(p.markdown_code_block)
        .font_family("monospace")
        .text_size(px(type_size::TERMINAL))
        .line_height(px(18.))
        .text_color(p.label_primary)
        .cursor_text()
        .track_focus(&app.terminal_focus.clone())
        .on_click(cx.listener(|app, _event, window, cx| {
            if app.terminal.is_none() {
                app.start_terminal(cx);
            }
            app.terminal_focus.focus(window);
            cx.notify();
        }))
        .on_key_down(cx.listener(Playground::on_terminal_key))
        .child(screen_body);

    let footer = div()
        .flex()
        .items_center()
        .justify_between()
        .px(px(12.))
        .py(px(6.))
        .border_t_1()
        .border_color(p.border_l1)
        .bg(p.bg_layer_1)
        .text_xs()
        .text_color(if focused {
            p.state_business_primary
        } else {
            p.label_caption
        })
        .child(if focused {
            "Foco ativo · digite comandos diretamente"
        } else {
            "Clique na tela do terminal para digitar"
        })
        .child(terminal_status(app));

    div()
        .flex()
        .flex_col()
        .size_full()
        .min_h_0()
        .rounded(px(radius::LG))
        .overflow_hidden()
        .border_1()
        .border_color(if focused {
            p.state_business_primary
        } else {
            p.border_l2
        })
        .bg(p.markdown_code_block)
        .child(chrome_bar)
        .child(screen)
        .child(footer)
}

fn terminal_action_pill(
    id: &'static str,
    label: &'static str,
    on_click: impl Fn(&gpui::ClickEvent, &mut Window, &mut gpui::App) + 'static,
) -> gpui::Stateful<Div> {
    let p = pal();
    div()
        .id(id)
        .cursor_pointer()
        .px(px(8.))
        .py(px(3.))
        .rounded(px(radius::SM))
        .bg(p.bg_layer_1)
        .border_1()
        .border_color(p.border_l2)
        .text_xs()
        .font_weight(gpui::FontWeight::MEDIUM)
        .text_color(p.label_secondary)
        .hover(|style| {
            style
                .bg(pal().interactive_bg_hover)
                .text_color(pal().label_primary)
        })
        .active(|style| style.bg(pal().interactive_bg_active))
        .on_click(on_click)
        .child(label)
}
