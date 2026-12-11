//! Adaptador Chromium via DevTools Protocol — substitui o Playwright.

pub mod browser;
pub mod client;
pub mod page;

pub use browser::{proxy_server_string, temp_user_data_dir, CdpBrowser, CdpContext, LaunchSpec};
pub use page::{CdpPage, Locator, WaitState};
