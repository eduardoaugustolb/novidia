use gpui::prelude::*;
use gpui::{Context, FocusHandle, KeyDownEvent, Window, div, px};

use crate::app::Playground;
use crate::theme::{color, solid};
use crate::ui::widgets::{Tone, badge, button};

/// Campo de entrada da conversa. O gpUI 0.2.2 não expõe um elemento de texto,
/// então a captura de teclado acontece via `FocusHandle` + `on_key_down`.
pub fn composer(app: &Playground, cx: &mut Context<Playground>) -> impl IntoElement {
    let focus = app.focus.clone();
    let empty = app.draft.trim().is_empty();
    let enabled = app.active_session.is_some() && !app.sending;

    let field = div()
        .flex_1()
        .min_w_0()
        .px(px(12.))
        .py(px(10.))
        .rounded(px(8.))
        .bg(solid(color::PANEL))
        .border_1()
        .border_color(solid(color::LINE))
        .text_sm()
        .text_color(solid(color::INK))
        .child(if empty {
            div()
                .text_color(solid(color::MUTED))
                .child("Escreva uma mensagem e envie com Enter…")
        } else {
            div().child(app.draft.clone())
        });

    let hint = div()
        .flex()
        .items_center()
        .gap(px(8.))
        .child(badge(
            if app.sending {
                "Enviando"
            } else {
                "Enter envia"
            },
            if app.sending { Tone::Busy } else { Tone::Muted },
        ))
        .child(div().text_xs().text_color(solid(color::MUTED)).child(
            match app.active_session.as_deref() {
                Some(id) => format!("Sessão {}", id),
                None => "Nenhuma sessão selecionada".to_string(),
            },
        ));

    div()
        .flex()
        .flex_col()
        .gap(px(8.))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(10.))
                .child(
                    field
                        .track_focus(&focus)
                        .on_key_down(cx.listener(Playground::on_composer_key)),
                )
                .child(button(
                    if app.sending { "Enviando…" } else { "Enviar" },
                    enabled,
                    cx.listener(|app, _event, _window, cx| app.send_draft(cx)),
                )),
        )
        .child(hint)
}

/// Rótulo usado pelo rodapé para indicar o modo de foco do compositor.
pub fn focus_label(handle: &FocusHandle, window: &mut Window) -> &'static str {
    if handle.is_focused(window) {
        "compositor em foco"
    } else {
        "compositor inativo"
    }
}

/// Traduz um evento de teclado do compositor para texto.
pub fn key_to_char(event: &KeyDownEvent) -> Option<char> {
    let raw = event.keystroke.key_char.as_ref()?;
    let mut chars = raw.chars();
    let first = chars.next()?;
    if chars.next().is_some() {
        return None;
    }
    if first == '\r' || first == '\n' {
        return None;
    }
    if first.is_control() {
        return None;
    }
    Some(first)
}
