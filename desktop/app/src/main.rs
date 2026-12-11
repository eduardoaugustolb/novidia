// Os DTOs do dashboard e os tokens de tema mantêm campos e constantes que
// ainda não são lidos por todas as seções do app.
#![allow(dead_code)]

mod api;
mod app;
mod backend;
mod daemon;
mod host;
mod projects;
mod terminal;
mod theme;
mod ui;
pub mod updater;

use std::sync::Arc;

use gpui::prelude::*;
use gpui::{App, Application, Bounds, WindowBounds, WindowOptions, px, size};

use crate::app::Playground;
use crate::backend::BackendManager;

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.get(1).map(String::as_str) == Some(daemon::INTERNAL_HOST_FLAG) {
        std::process::exit(daemon::run_internal_host(&args[2..]));
    }

    let backend = Arc::new(BackendManager::from_env());
    let app_backend = Arc::clone(&backend);

    Application::new().run(move |cx: &mut App| {
        let bounds = Bounds::centered(None, size(px(1280.), px(860.)), cx);
        let backend_for_window = Arc::clone(&app_backend);
        cx.open_window(
            WindowOptions {
                app_id: Some("novidia".into()),
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                ..Default::default()
            },
            move |_, cx| cx.new(|cx| Playground::new_with_backend(backend_for_window, cx)),
        )
        .expect("falha ao abrir a janela do NOVIDIA Playground");
    });

    backend.shutdown();
}
