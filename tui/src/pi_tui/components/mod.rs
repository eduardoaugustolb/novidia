//! Port de `pi-tui/components/*`.

use std::rc::Rc;

pub mod alt_screen_flash;
pub mod box_component;
pub mod cancellable_loader;
pub mod editor;
pub mod h_stack;
pub mod image;
pub mod input;
pub mod loader;
pub mod mouse_region;
pub mod scroll_view;
pub mod select_list;
pub mod settings_list;
pub mod spacer;
pub mod stack;
pub mod text;
pub mod truncated_text;
pub mod v_stack;

pub type ThemeFn = Rc<dyn Fn(&str) -> String>;

pub fn identity_fn() -> ThemeFn {
    Rc::new(|s: &str| s.to_string())
}

pub fn const_fn(text: &str) -> ThemeFn {
    let owned = text.to_string();
    Rc::new(move |_: &str| owned.clone())
}
