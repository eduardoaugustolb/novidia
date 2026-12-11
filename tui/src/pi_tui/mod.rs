//! Port Rust de `tui/src/pi-tui/*` (ver `../PARITY.md`).
//!
//! A arquitetura espelha o TS: componentes com `render(width) -> Vec<String>`,
//! `TuiBase` como container com cadeia de foco e render agendado, e o
//! `TuiAltScreen` fullscreen com viewport rolável — a via usada pelo app.

pub mod alt_screen_search;
pub mod animation_frame;
pub mod autocomplete;
pub mod colors;
pub mod components;
pub mod editor_component;
pub mod fuzzy;
pub mod keybindings;
pub mod keys;
pub mod kill_ring;
pub mod layout;
pub mod oklab;
pub mod paste_burst;
pub mod program_resume;
pub mod program_status;
pub mod stdin_buffer;
pub mod terminal;
pub mod terminal_colors;
pub mod terminal_image;
pub mod tui;
pub mod tui_alt_screen;
pub mod tui_main_screen;
pub mod undo_stack;
pub mod utils;
pub mod wheel_scroll;
pub mod word_navigation;
