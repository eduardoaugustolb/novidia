//! Painel direito (dock) do frame: abas de página por sessão.

use gpui::prelude::*;
use gpui::{Context, div, px};

use crate::app::Playground;
use crate::theme::{color, solid};

/// Painel direito completo.
pub fn rightbar(app: &Playground, cx: &mut Context<Playground>) -> gpui::Div {
    let _ = (app, cx);
    div()
        .flex()
        .flex_col()
        .size_full()
        .bg(solid(color::RAIL))
        .child(div().px(px(12.)).py(px(8.)).text_color(solid(color::INK)).child("Painel direito"))
}
