//! Painel direito (dock) do frame: barra única estilo DockKit com abas
//! registradas no topo (13px, barra inferior azul de 2px na aba ativa), modo
//! tela cheia, fechamento do painel e conteúdo acoplado (Arquivos, Terminal,
//! Plano, Aprovações e Entregáveis).

use gpui::prelude::*;
use gpui::{Context, Div, SharedString, StatefulInteractiveElement, Window, div, px};

use crate::app::{Playground, RightbarTab};
use crate::theme::{palette, radius, type_size};
use crate::ui::layout::RightbarMode;
use crate::ui::widgets::{Tone, badge, button_small};

/// Paleta ativa (respeita a troca de tema em runtime).
fn pal() -> &'static crate::theme::Palette {
    palette()
}

/// Painel direito completo: barra única DockKit (abas + ações) e corpo rolável.
pub fn rightbar(app: &Playground, window: &Window, cx: &mut Context<Playground>) -> Div {
    div()
        .flex()
        .flex_col()
        .size_full()
        .min_h_0()
        .bg(pal().bg_base)
        .child(dock_bar(app, cx))
        .child(
            div()
                .id("rightbar-scroll-body")
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .p(px(12.))
                .child(tab_content(app, window, cx)),
        )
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
                .on_click(cx.listener(move |app, _event, _window, cx| {
                    app.rightbar_tab = tab;
                    if tab == RightbarTab::Files && !app.workspace_files_loaded && app.host_online {
                        app.load_workspace_dir(None, cx);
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
        .h(px(44.))
        .px(px(10.))
        .pt(px(6.))
        .border_b_1()
        .border_color(pal().border_l2)
        .child(tabs)
        .child(controls)
}

fn dock_icon_button(
    id: &'static str,
    glyph: &'static str,
    on_click: impl Fn(&gpui::ClickEvent, &mut Window, &mut gpui::App) + 'static,
) -> gpui::Stateful<Div> {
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
        .child(glyph)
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

/// Conteúdo da aba ativa.
fn tab_content(app: &Playground, window: &Window, cx: &mut Context<Playground>) -> Div {
    match app.rightbar_tab {
        RightbarTab::Files => crate::ui::files::render(app, window, cx),
        RightbarTab::Terminal => terminal(app, window, cx),
        RightbarTab::Plan => crate::ui::plan::render(app, cx),
        RightbarTab::Approvals => crate::ui::approvals::render(app, cx),
        RightbarTab::Deliverables => crate::ui::deliverables::render(app, cx),
    }
}

/// Badge de estado do terminal na aba do dock.
fn terminal_status(app: &Playground) -> Div {
    if app.terminal.is_some() {
        badge("PTY em execução", Tone::Ready)
    } else {
        badge("Parado", Tone::Muted)
    }
}

/// Terminal local na aba do dock: saída do PTY rolável, campo com foco real e ações.
fn terminal(app: &Playground, window: &Window, cx: &mut Context<Playground>) -> Div {
    let running = app.terminal.is_some();
    let focused = app.terminal_focus.is_focused(window);

    let output = div()
        .id("rightbar-terminal-output")
        .flex_1()
        .min_h_0()
        .overflow_y_scroll()
        .px(px(12.))
        .py(px(10.))
        .rounded(px(radius::LG))
        .bg(pal().markdown_code_block)
        .border_1()
        .border_color(pal().border_l2)
        .font_family("monospace")
        .text_size(px(type_size::TERMINAL))
        .text_color(pal().label_primary)
        .child(if app.terminal_lines.is_empty() {
            div()
                .text_color(pal().label_caption)
                .child("Inicie o terminal para abrir um shell local.")
        } else {
            div().flex().flex_col().gap(px(2.)).children(
                app.terminal_lines
                    .iter()
                    .map(|line| div().child(line.clone())),
            )
        });

    let field = div()
        .id("rightbar-terminal-input")
        .flex_1()
        .min_w_0()
        .px(px(10.))
        .py(px(7.))
        .rounded(px(radius::MD))
        .bg(pal().markdown_code_block)
        .border_1()
        .border_color(if focused {
            pal().state_business_primary
        } else {
            pal().border_l2
        })
        .font_family("monospace")
        .text_size(px(type_size::TERMINAL))
        .text_color(pal().label_primary)
        .cursor_text()
        .track_focus(&app.terminal_focus.clone())
        .on_click(cx.listener(|app, _event, window, _cx| {
            app.terminal_focus.focus(window);
        }))
        .on_key_down(cx.listener(Playground::on_terminal_key))
        .child(if app.terminal_draft.is_empty() {
            div().text_color(pal().label_caption).child("$ ")
        } else {
            div().child(format!("$ {}", app.terminal_draft))
        });

    div()
        .flex()
        .flex_col()
        .gap(px(10.))
        .size_full()
        .min_h_0()
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap(px(8.))
                .child(
                    div()
                        .text_xs()
                        .text_color(pal().label_caption)
                        .child("Shell local do workspace"),
                )
                .child(terminal_status(app)),
        )
        .child(output)
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .child(field)
                .child(button_small(
                    if running { "Em execução" } else { "Iniciar" },
                    !running,
                    cx.listener(|app, _event, _window, cx| app.start_terminal(cx)),
                ))
                .child(button_small(
                    "Enviar",
                    running,
                    cx.listener(|app, _event, _window, cx| app.send_terminal_line(cx)),
                )),
        )
}
