//! Barra lateral do frame: marca, ação de nova sessão, painéis globais e
//! navegador de sessões. Espelha o slot `sidebar` do frame do harness.

use gpui::prelude::*;
use gpui::{Context, div, px};

use crate::app::Playground;
use crate::theme::{color, solid};

/// Barra lateral completa.
pub fn sidebar(app: &Playground, cx: &mut Context<Playground>) -> gpui::Div {
    let _ = (app, cx);
    div()
        .flex()
        .flex_col()
        .size_full()
        .bg(solid(color::RAIL))
        .px(px(8.))
        .py(px(8.))
        .child(div().text_color(solid(color::INK)).child("NOVIDIA"))
}
