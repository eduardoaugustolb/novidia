//! Conversa da sessão ativa: timeline de mensagens, ferramentas, aprovações
//! e compositor. Ocupa o slot `main` do frame quando nenhuma seção global está
//! selecionada.

use gpui::prelude::*;
use gpui::{Context, div, px};

use crate::app::Playground;
use crate::theme::{color, solid};

/// Conversa da sessão ativa.
pub fn conversation(app: &Playground, cx: &mut Context<Playground>) -> gpui::Div {
    let _ = (app, cx);
    div()
        .flex()
        .flex_col()
        .size_full()
        .min_w_0()
        .bg(solid(color::CANVAS))
        .child(div().px(px(20.)).py(px(16.)).text_color(solid(color::INK)).child("Conversa"))
}
