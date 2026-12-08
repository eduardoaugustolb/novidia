use std::path::PathBuf;
use std::sync::Arc;

use async_trait::async_trait;
use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64;
use serde::Serialize;
use serde_json::{Value, json};

use crate::cdp::{BrowserSession, PageId, PageLink};
use crate::computer::{ComputerUse, DesktopKey, MouseButton, Point};
use crate::error::{BrowserError, Result};
use crate::policy::{
    Action, ActionPolicy, AllowConfirmation, ConfirmationDecision, ConfirmationHandler,
};
use crate::web::WebFetcher;

/// Structured result returned to an agent tool caller.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ToolResult {
    pub text: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub links: Vec<PageLink>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub image_base64: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub coordinates: Option<Point>,
    #[serde(skip_serializing_if = "serde_json::Map::is_empty")]
    pub metadata: serde_json::Map<String, Value>,
}

impl ToolResult {
    pub fn text(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            links: Vec::new(),
            image_base64: None,
            coordinates: None,
            metadata: serde_json::Map::new(),
        }
    }
}

/// Model-facing tool contract. The `agent` crate can adapt this directly to
/// its registry; the JSON schema uses standard JSON Schema vocabulary.
#[async_trait]
pub trait AgentTool: Send + Sync {
    fn name(&self) -> &str;
    fn description(&self) -> &str;
    fn input_schema(&self) -> Value;
    async fn execute(&self, arguments: Value) -> Result<ToolResult>;
}

fn required_string(arguments: &Value, key: &str) -> Result<String> {
    arguments
        .get(key)
        .and_then(Value::as_str)
        .filter(|value| !value.trim().is_empty())
        .map(str::to_owned)
        .ok_or_else(|| BrowserError::InvalidArguments(format!("{key} must be a non-empty string")))
}

/// Browser control tool (`browser`).
pub struct BrowserTool {
    session: Arc<BrowserSession>,
    current_page: tokio::sync::Mutex<Option<PageId>>,
}

impl BrowserTool {
    pub fn new(session: Arc<BrowserSession>) -> Self {
        Self {
            session,
            current_page: tokio::sync::Mutex::new(None),
        }
    }

    pub fn session(&self) -> &Arc<BrowserSession> {
        &self.session
    }

    async fn page(&self) -> Result<PageId> {
        self.current_page
            .lock()
            .await
            .clone()
            .ok_or_else(|| BrowserError::InvalidArguments("no page is open".into()))
    }
}

#[async_trait]
impl AgentTool for BrowserTool {
    fn name(&self) -> &str {
        "browser"
    }

    fn description(&self) -> &str {
        "Control a Chromium browser over CDP: open/navigate pages, extract text and links, execute JavaScript, capture screenshots, click selectors, and type text."
    }

    fn input_schema(&self) -> Value {
        browser_tool_schema()
    }

    async fn execute(&self, arguments: Value) -> Result<ToolResult> {
        let action = required_string(&arguments, "action")?;
        match action.as_str() {
            "open" => {
                let url = required_string(&arguments, "url")?;
                let page = self.session.open_page(&url).await?;
                *self.current_page.lock().await = Some(page);
                Ok(ToolResult::text(format!("Opened {url}")))
            }
            "navigate" => {
                let url = required_string(&arguments, "url")?;
                let page = self.page().await?;
                self.session.navigate(page, &url).await?;
                Ok(ToolResult::text(format!("Navigated to {url}")))
            }
            "extract" => {
                let page = self.page().await?;
                let content = self.session.extract_content(page).await?;
                let mut result = ToolResult::text(content.text.clone());
                result.links = content.links;
                if let Some(title) = content.title {
                    result.metadata.insert("title".into(), Value::String(title));
                }
                Ok(result)
            }
            "execute_script" => {
                let script = arguments
                    .get("script")
                    .and_then(Value::as_str)
                    .or_else(|| arguments.get("text").and_then(Value::as_str))
                    .ok_or_else(|| {
                        BrowserError::InvalidArguments("script must be a string".into())
                    })?;
                let page = self.page().await?;
                let value = self.session.execute_script(page, script).await?;
                Ok(ToolResult::text(
                    serde_json::to_string_pretty(&value).unwrap_or_else(|_| value.to_string()),
                ))
            }
            "screenshot" => {
                let page = self.page().await?;
                let png = self.session.screenshot(page).await?;
                let mut result = ToolResult::text("Captured browser screenshot");
                result.image_base64 = Some(BASE64.encode(png));
                Ok(result)
            }
            "click" => {
                let selector = required_string(&arguments, "selector")?;
                let page = self.page().await?;
                self.session.click(page, &selector).await?;
                Ok(ToolResult::text(format!("Clicked {selector}")))
            }
            "type" => {
                let selector = required_string(&arguments, "selector")?;
                let text = required_string(&arguments, "text")?;
                let page = self.page().await?;
                self.session.type_text(page, &selector, &text).await?;
                Ok(ToolResult::text(format!("Typed into {selector}")))
            }
            other => Err(BrowserError::InvalidArguments(format!(
                "unknown browser action: {other}"
            ))),
        }
    }
}

/// Desktop automation tool (`computer`).
pub struct ComputerTool {
    computer: Arc<ComputerUse>,
}

impl ComputerTool {
    pub fn new(computer: Arc<ComputerUse>) -> Self {
        Self { computer }
    }
}

#[async_trait]
impl AgentTool for ComputerTool {
    fn name(&self) -> &str {
        "computer"
    }

    fn description(&self) -> &str {
        "Automate the desktop: capture the screen, move and click the mouse, type text, and press keys."
    }

    fn input_schema(&self) -> Value {
        computer_tool_schema()
    }

    async fn execute(&self, arguments: Value) -> Result<ToolResult> {
        let action = required_string(&arguments, "action")?;
        match action.as_str() {
            "screenshot" => {
                let frame = self.computer.screenshot().await?;
                let mut result = ToolResult::text("Captured desktop screenshot");
                result.image_base64 = Some(BASE64.encode(frame.png));
                result
                    .metadata
                    .insert("width".into(), json!(frame.size.width));
                result
                    .metadata
                    .insert("height".into(), json!(frame.size.height));
                Ok(result)
            }
            "move_mouse" => {
                let point = point_from(&arguments)?;
                self.computer.move_mouse(point).await?;
                let mut result = ToolResult::text("Moved desktop mouse");
                result.coordinates = Some(point);
                Ok(result)
            }
            "click" => {
                let button = match arguments.get("button").and_then(Value::as_str) {
                    Some("middle") => MouseButton::Middle,
                    Some("right") => MouseButton::Right,
                    Some("left") | None => MouseButton::Left,
                    Some(other) => {
                        return Err(BrowserError::InvalidArguments(format!(
                            "unknown mouse button: {other}"
                        )));
                    }
                };
                let point = if arguments.get("x").is_some() || arguments.get("y").is_some() {
                    Some(point_from(&arguments)?)
                } else {
                    None
                };
                self.computer.click(button, point).await?;
                let mut result = ToolResult::text("Clicked desktop mouse");
                result.coordinates = point;
                Ok(result)
            }
            "type" => {
                let text = required_string(&arguments, "text")?;
                self.computer.type_text(&text).await?;
                Ok(ToolResult::text("Typed desktop text"))
            }
            "key" => {
                let key = desktop_key(&arguments)?;
                self.computer.press_key(key).await?;
                Ok(ToolResult::text("Pressed desktop key"))
            }
            other => Err(BrowserError::InvalidArguments(format!(
                "unknown computer action: {other}"
            ))),
        }
    }
}

/// URL fetch/download tool (`web`).
pub struct WebTool {
    fetcher: Arc<WebFetcher>,
    action_policy: ActionPolicy,
    confirmation: Arc<dyn ConfirmationHandler>,
}

impl WebTool {
    /// Build a tool that allows every action. Use [`WebTool::with_approvals`]
    /// when the host must approve downloads.
    pub fn new(fetcher: Arc<WebFetcher>) -> Self {
        Self {
            fetcher,
            action_policy: ActionPolicy::new(),
            confirmation: Arc::new(AllowConfirmation),
        }
    }

    /// Build a tool with an explicit approval policy.
    pub fn with_approvals(
        fetcher: Arc<WebFetcher>,
        action_policy: ActionPolicy,
        confirmation: Arc<dyn ConfirmationHandler>,
    ) -> Self {
        Self {
            fetcher,
            action_policy,
            confirmation,
        }
    }

    async fn authorize_download(&self, url: &str) -> Result<()> {
        self.action_policy.check_allowed(Action::Download)?;
        if self.action_policy.requires_confirmation(Action::Download) {
            let decision = self
                .confirmation
                .confirm(Action::Download, &format!("download {url}"))
                .await?;
            if decision != ConfirmationDecision::Allow {
                return Err(BrowserError::ActionDenied(format!("download {url}")));
            }
        }
        Ok(())
    }
}

#[async_trait]
impl AgentTool for WebTool {
    fn name(&self) -> &str {
        "web"
    }

    fn description(&self) -> &str {
        "Fetch an HTTP(S) URL and return decoded text/markdown, or download it to a local file."
    }

    fn input_schema(&self) -> Value {
        json!({
            "type": "object",
            "additionalProperties": false,
            "required": ["action", "url"],
            "properties": {
                "action": { "type": "string", "enum": ["fetch", "download"] },
                "url": { "type": "string" },
                "destination": { "type": "string", "description": "Destination path for download." }
            }
        })
    }

    async fn execute(&self, arguments: Value) -> Result<ToolResult> {
        let action = required_string(&arguments, "action")?;
        let url = required_string(&arguments, "url")?;
        match action.as_str() {
            "fetch" => {
                let fetched = self.fetcher.fetch(&url).await?;
                let mut result = ToolResult::text(fetched.content.markdown.clone());
                result.metadata.insert("url".into(), json!(fetched.url));
                result
                    .metadata
                    .insert("status_code".into(), json!(fetched.status_code));
                result
                    .metadata
                    .insert("truncated".into(), json!(fetched.truncated));
                if let Some(title) = fetched.content.title {
                    result.metadata.insert("title".into(), json!(title));
                }
                Ok(result)
            }
            "download" => {
                let destination = arguments
                    .get("destination")
                    .and_then(Value::as_str)
                    .ok_or_else(|| {
                        BrowserError::InvalidArguments(
                            "destination is required for download".into(),
                        )
                    })?;
                self.authorize_download(&url).await?;
                let path = self
                    .fetcher
                    .download(&url, PathBuf::from(destination))
                    .await?;
                Ok(ToolResult::text(format!(
                    "Downloaded {url} to {}",
                    path.display()
                )))
            }
            other => Err(BrowserError::InvalidArguments(format!(
                "unknown web action: {other}"
            ))),
        }
    }
}

fn point_from(arguments: &Value) -> Result<Point> {
    let x = arguments.get("x").and_then(Value::as_i64).unwrap_or(0);
    let y = arguments.get("y").and_then(Value::as_i64).unwrap_or(0);
    let x = i16::try_from(x)
        .map_err(|_| BrowserError::InvalidArguments("x is outside the supported range".into()))?;
    let y = i16::try_from(y)
        .map_err(|_| BrowserError::InvalidArguments("y is outside the supported range".into()))?;
    Ok(Point { x, y })
}

fn desktop_key(arguments: &Value) -> Result<DesktopKey> {
    let key = required_string(arguments, "key")?;
    match key.to_ascii_lowercase().as_str() {
        "return" => Ok(DesktopKey::Return),
        "enter" => Ok(DesktopKey::Enter),
        "escape" | "esc" => Ok(DesktopKey::Escape),
        "tab" => Ok(DesktopKey::Tab),
        "backspace" => Ok(DesktopKey::Backspace),
        "delete" | "del" => Ok(DesktopKey::Delete),
        "left" => Ok(DesktopKey::Left),
        "right" => Ok(DesktopKey::Right),
        "up" => Ok(DesktopKey::Up),
        "down" => Ok(DesktopKey::Down),
        "home" => Ok(DesktopKey::Home),
        "end" => Ok(DesktopKey::End),
        "pageup" => Ok(DesktopKey::PageUp),
        "pagedown" => Ok(DesktopKey::PageDown),
        other if other.starts_with('f') && other[1..].parse::<u8>().is_ok() => {
            Ok(DesktopKey::F(other[1..].parse::<u8>().unwrap_or_default()))
        }
        other => Err(BrowserError::InvalidArguments(format!(
            "unknown desktop key: {other}"
        ))),
    }
}

/// JSON schema for the browser tool.
pub fn browser_tool_schema() -> Value {
    json!({
        "type": "object",
        "additionalProperties": false,
        "required": ["action"],
        "properties": {
            "action": {
                "type": "string",
                "enum": ["open", "navigate", "extract", "execute_script", "screenshot", "click", "type"]
            },
            "url": { "type": "string", "description": "HTTP(S) URL for open/navigate." },
            "selector": { "type": "string", "description": "CSS selector for click/type." },
            "text": { "type": "string", "description": "Text to type, or JavaScript to execute." },
            "script": { "type": "string", "description": "JavaScript expression to evaluate." }
        }
    })
}

/// JSON schema for the desktop automation tool.
pub fn computer_tool_schema() -> Value {
    json!({
        "type": "object",
        "additionalProperties": false,
        "required": ["action"],
        "properties": {
            "action": {
                "type": "string",
                "enum": ["screenshot", "move_mouse", "click", "type", "key"]
            },
            "x": { "type": "integer", "minimum": 0 },
            "y": { "type": "integer", "minimum": 0 },
            "button": { "type": "string", "enum": ["left", "middle", "right"] },
            "text": { "type": "string" },
            "key": { "type": "string" }
        }
    })
}
