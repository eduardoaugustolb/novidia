//! Browser, desktop automation, and web retrieval capabilities for the harness.
//!
//! The crate deliberately owns no plugin runtime dependency. It exposes traits
//! and concrete backends that the `agent`, `app`, and `host` crates can adapt
//! to their registries and approval flows.

mod cdp;
mod computer;
mod error;
mod policy;
mod tool;
mod web;

pub use cdp::{BrowserBackend, BrowserSession, CdpBackend, CdpConfig, PageContent, PageLink};
pub use computer::{
    CapturedScreen, ComputerUse, DesktopKey, InputInjector, MouseButton, Point, ScreenCapture,
    ScreenSize, X11Backend,
};
pub use error::{BrowserError, Result};
pub use policy::{
    Action, ActionPolicy, AllowConfirmation, ConfirmationDecision, ConfirmationHandler,
    DenyConfirmation, DomainPolicy, DomainRule,
};
pub use tool::{
    AgentTool, BrowserTool, ComputerTool, ToolResult, WebTool, browser_tool_schema,
    computer_tool_schema,
};
pub use web::{
    ContentKind, ExtractedContent, FetchLimits, WebFetchResult, WebFetcher, classify_content_type,
    extract_html,
};
