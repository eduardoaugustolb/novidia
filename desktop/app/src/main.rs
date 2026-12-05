// Os DTOs do dashboard e os tokens de tema mantêm campos e constantes que
// ainda não são lidos por todas as seções do app.
#![allow(dead_code)]

mod api;
mod app;
mod host;
mod terminal;
mod theme;
mod ui;

use gpui::prelude::*;
use gpui::{App, Application, Bounds, WindowBounds, WindowOptions, px, size};

use crate::app::Playground;

fn main() {
    Application::new().run(|cx: &mut App| {
        let bounds = Bounds::centered(None, size(px(1280.), px(860.)), cx);
        cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                ..Default::default()
            },
            |_, cx| cx.new(Playground::new),
        )
        .expect("falha ao abrir a janela do NOVIDIA Playground");
    });
}
