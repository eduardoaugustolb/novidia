use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use async_trait::async_trait;
use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64;
use futures_util::{SinkExt, StreamExt};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::net::TcpStream;
use tokio::sync::Mutex;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream};

use crate::error::{BrowserError, Result};
use crate::policy::{
    Action, ActionPolicy, ConfirmationDecision, ConfirmationHandler, DomainPolicy,
};

/// Identifier of a page owned by a browser backend.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct PageId(pub String);

/// A hyperlink extracted from a page.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PageLink {
    pub text: String,
    pub href: String,
}

/// Readable page content.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PageContent {
    pub title: Option<String>,
    pub text: String,
    pub links: Vec<PageLink>,
}

/// Backend-independent browser operations.
#[async_trait]
pub trait BrowserBackend: Send + Sync {
    async fn open_page(&self, url: &str) -> Result<PageId>;
    async fn close_page(&self, page: PageId) -> Result<()>;
    async fn navigate(&self, page: PageId, url: &str) -> Result<()>;
    async fn wait_for_load(&self, page: PageId, timeout: Duration) -> Result<()>;
    async fn extract_content(&self, page: PageId) -> Result<PageContent>;
    async fn execute_script(&self, page: PageId, script: &str) -> Result<Value>;
    async fn screenshot(&self, page: PageId) -> Result<Vec<u8>>;
    async fn click(&self, page: PageId, selector: &str) -> Result<()>;
    async fn type_text(&self, page: PageId, selector: &str, text: &str) -> Result<()>;
}

/// CDP connection settings.
#[derive(Debug, Clone)]
pub struct CdpConfig {
    /// HTTP endpoint used to discover the browser WebSocket URL.
    pub http_endpoint: String,
    /// Load timeout used by [`BrowserSession`].
    pub load_timeout: Duration,
}

impl Default for CdpConfig {
    fn default() -> Self {
        Self {
            http_endpoint: "http://127.0.0.1:9222".into(),
            load_timeout: Duration::from_secs(30),
        }
    }
}

struct Connection {
    socket: WebSocketStream<MaybeTlsStream<TcpStream>>,
    next_id: u64,
}

#[derive(Debug, Deserialize)]
struct VersionResponse {
    #[serde(rename = "webSocketDebuggerUrl")]
    web_socket_debugger_url: String,
}

#[derive(Debug, Serialize)]
struct CdpRequest {
    id: u64,
    method: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    params: Option<Value>,
    #[serde(rename = "sessionId", skip_serializing_if = "Option::is_none")]
    session_id: Option<String>,
}

/// A real Chrome DevTools Protocol backend.
pub struct CdpBackend {
    config: CdpConfig,
    connection: Mutex<Option<Connection>>,
    pages: Mutex<HashMap<PageId, String>>,
}

impl CdpBackend {
    pub fn new(config: CdpConfig) -> Self {
        Self {
            config,
            connection: Mutex::new(None),
            pages: Mutex::new(HashMap::new()),
        }
    }

    pub fn with_defaults() -> Self {
        Self::new(CdpConfig::default())
    }

    async fn connect(&self) -> Result<()> {
        let mut guard = self.connection.lock().await;
        if guard.is_some() {
            return Ok(());
        }
        let version_url = format!(
            "{}/json/version",
            self.config.http_endpoint.trim_end_matches('/')
        );
        let version: VersionResponse = reqwest::get(version_url)
            .await?
            .error_for_status()?
            .json()
            .await?;
        let request = version
            .web_socket_debugger_url
            .as_str()
            .into_client_request()?;
        let (socket, _) = tokio_tungstenite::connect_async(request).await?;
        *guard = Some(Connection { socket, next_id: 0 });
        Ok(())
    }

    async fn command(
        &self,
        method: &str,
        params: Option<Value>,
        session_id: Option<&str>,
    ) -> Result<Value> {
        self.connect().await?;
        let mut guard = self.connection.lock().await;
        let connection = guard
            .as_mut()
            .ok_or_else(|| BrowserError::backend("CDP connection is not available"))?;
        let id = connection.next_id;
        connection.next_id += 1;
        let request = CdpRequest {
            id,
            method: method.to_owned(),
            params,
            session_id: session_id.map(str::to_owned),
        };
        let payload = serde_json::to_string(&request)?;
        connection
            .socket
            .send(Message::Text(payload.into()))
            .await
            .map_err(|error| {
                BrowserError::backend(format!("failed to send CDP command: {error}"))
            })?;

        loop {
            let message = connection
                .socket
                .next()
                .await
                .ok_or_else(|| BrowserError::backend("CDP WebSocket closed"))?
                .map_err(|error| BrowserError::backend(format!("CDP receive failed: {error}")))?;
            let text = match message {
                Message::Text(text) => text.to_string(),
                Message::Binary(data) => String::from_utf8(data.to_vec())
                    .map_err(|error| BrowserError::InvalidResponse(error.to_string()))?,
                Message::Close(_) => {
                    *guard = None;
                    return Err(BrowserError::backend("CDP WebSocket was closed"));
                }
                Message::Ping(_) | Message::Pong(_) | Message::Frame(_) => continue,
            };
            let value: Value = serde_json::from_str(&text)?;
            if value.get("id").and_then(Value::as_u64) != Some(id) {
                continue;
            }
            if let Some(error) = value.get("error") {
                return Err(BrowserError::Protocol(
                    error
                        .get("message")
                        .and_then(Value::as_str)
                        .unwrap_or("unknown CDP error")
                        .to_owned(),
                ));
            }
            return Ok(value.get("result").cloned().unwrap_or(Value::Null));
        }
    }

    async fn session(&self, page: PageId) -> Result<String> {
        self.pages
            .lock()
            .await
            .get(&page)
            .cloned()
            .ok_or_else(|| BrowserError::backend(format!("unknown page {}", page.0)))
    }
}

#[async_trait]
impl BrowserBackend for CdpBackend {
    async fn open_page(&self, url: &str) -> Result<PageId> {
        let result = self
            .command("Target.createTarget", Some(json!({ "url": url })), None)
            .await?;
        let target_id = result
            .get("targetId")
            .and_then(Value::as_str)
            .ok_or_else(|| {
                BrowserError::InvalidResponse("Target.createTarget returned no targetId".into())
            })?
            .to_owned();
        let attached = self
            .command(
                "Target.attachToTarget",
                Some(json!({ "targetId": target_id, "flatten": true })),
                None,
            )
            .await?;
        let session_id = attached
            .get("sessionId")
            .and_then(Value::as_str)
            .ok_or_else(|| {
                BrowserError::InvalidResponse("Target.attachToTarget returned no sessionId".into())
            })?
            .to_owned();
        let page = PageId(target_id);
        self.pages.lock().await.insert(page.clone(), session_id);
        Ok(page)
    }

    async fn close_page(&self, page: PageId) -> Result<()> {
        let _session = self.session(page.clone()).await.ok();
        self.command(
            "Target.closeTarget",
            Some(json!({ "targetId": page.0 })),
            None,
        )
        .await?;
        self.pages.lock().await.remove(&page);
        Ok(())
    }

    async fn navigate(&self, page: PageId, url: &str) -> Result<()> {
        let session = self.session(page).await?;
        let result = self
            .command("Page.navigate", Some(json!({ "url": url })), Some(&session))
            .await?;
        if let Some(error) = result.get("errorText").and_then(Value::as_str) {
            return Err(BrowserError::Protocol(error.to_owned()));
        }
        Ok(())
    }

    async fn wait_for_load(&self, page: PageId, timeout: Duration) -> Result<()> {
        let session = self.session(page).await?;
        let deadline = Instant::now() + timeout;
        loop {
            let result = self
                .command(
                    "Runtime.evaluate",
                    Some(json!({ "expression": "document.readyState", "returnByValue": true })),
                    Some(&session),
                )
                .await?;
            let state = result
                .get("result")
                .and_then(|value| value.get("value"))
                .and_then(Value::as_str);
            if matches!(state, Some("interactive" | "complete")) {
                return Ok(());
            }
            if Instant::now() >= deadline {
                return Err(BrowserError::Timeout("page load timed out".into()));
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }

    async fn extract_content(&self, page: PageId) -> Result<PageContent> {
        let script = r#"(() => ({
          title: document.title || null,
          text: (document.body ? document.body.innerText : document.documentElement.innerText || '').trim(),
          links: Array.from(document.querySelectorAll('a[href]')).map(a => ({
            text: (a.innerText || a.textContent || '').trim(),
            href: a.href
          }))
        }))()"#;
        let value = self.execute_script(page, script).await?;
        Ok(PageContent {
            title: value
                .get("title")
                .and_then(Value::as_str)
                .map(str::to_owned),
            text: value
                .get("text")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned(),
            links: value
                .get("links")
                .and_then(Value::as_array)
                .map(|links| {
                    links
                        .iter()
                        .filter_map(|link| {
                            Some(PageLink {
                                text: link.get("text")?.as_str()?.to_owned(),
                                href: link.get("href")?.as_str()?.to_owned(),
                            })
                        })
                        .collect()
                })
                .unwrap_or_default(),
        })
    }

    async fn execute_script(&self, page: PageId, script: &str) -> Result<Value> {
        let session = self.session(page).await?;
        let result = self
            .command(
                "Runtime.evaluate",
                Some(json!({
                    "expression": script,
                    "returnByValue": true,
                    "awaitPromise": true
                })),
                Some(&session),
            )
            .await?;
        if let Some(details) = result.get("exceptionDetails") {
            let message = details
                .get("exception")
                .and_then(|exception| exception.get("description"))
                .and_then(Value::as_str)
                .unwrap_or("JavaScript exception");
            return Err(BrowserError::Protocol(message.to_owned()));
        }
        Ok(result
            .get("result")
            .and_then(|value| value.get("value"))
            .cloned()
            .unwrap_or(Value::Null))
    }

    async fn screenshot(&self, page: PageId) -> Result<Vec<u8>> {
        let session = self.session(page).await?;
        let result = self
            .command(
                "Page.captureScreenshot",
                Some(json!({ "format": "png", "captureBeyondViewport": false })),
                Some(&session),
            )
            .await?;
        let encoded = result
            .get("data")
            .and_then(Value::as_str)
            .ok_or_else(|| BrowserError::InvalidResponse("screenshot returned no data".into()))?;
        BASE64
            .decode(encoded)
            .map_err(|error| BrowserError::InvalidResponse(error.to_string()))
    }

    async fn click(&self, page: PageId, selector: &str) -> Result<()> {
        let script = format!(
            r#"(() => {{
              const element = document.querySelector({});
              if (!element) return false;
              element.scrollIntoView({{block: 'center', inline: 'center'}});
              element.click();
              return true;
            }})()"#,
            serde_json::to_string(selector)?
        );
        let clicked = self.execute_script(page, &script).await?;
        if clicked.as_bool() == Some(true) {
            Ok(())
        } else {
            Err(BrowserError::backend(format!(
                "selector did not match an element: {selector}"
            )))
        }
    }

    async fn type_text(&self, page: PageId, selector: &str, text: &str) -> Result<()> {
        let script = format!(
            r#"(() => {{
              const element = document.querySelector({});
              if (!element) return false;
              element.focus();
              if ('value' in element) element.value = '';
              return true;
            }})()"#,
            serde_json::to_string(selector)?
        );
        let focused = self.execute_script(page.clone(), &script).await?;
        if focused.as_bool() != Some(true) {
            return Err(BrowserError::backend(format!(
                "selector did not match an element: {selector}"
            )));
        }
        let session = self.session(page).await?;
        self.command(
            "Input.insertText",
            Some(json!({ "text": text })),
            Some(&session),
        )
        .await?;
        Ok(())
    }
}

/// Policy-enforcing browser facade used by tools and host integrations.
pub struct BrowserSession {
    backend: Arc<dyn BrowserBackend>,
    domain_policy: DomainPolicy,
    action_policy: ActionPolicy,
    confirmation: Arc<dyn ConfirmationHandler>,
    action_timeout: Duration,
    load_timeout: Duration,
}

impl BrowserSession {
    pub fn new(
        backend: Arc<dyn BrowserBackend>,
        domain_policy: DomainPolicy,
        action_policy: ActionPolicy,
        confirmation: Arc<dyn ConfirmationHandler>,
    ) -> Self {
        Self {
            backend,
            domain_policy,
            action_policy,
            confirmation,
            action_timeout: Duration::from_secs(30),
            load_timeout: Duration::from_secs(30),
        }
    }

    pub fn with_action_timeout(mut self, timeout: Duration) -> Self {
        self.action_timeout = timeout;
        self
    }

    pub fn with_load_timeout(mut self, timeout: Duration) -> Self {
        self.load_timeout = timeout;
        self
    }

    pub fn backend(&self) -> &Arc<dyn BrowserBackend> {
        &self.backend
    }

    async fn authorize(&self, action: Action, description: &str) -> Result<()> {
        self.action_policy.check_allowed(action)?;
        if self.action_policy.requires_confirmation(action) {
            let decision = self.confirmation.confirm(action, description).await?;
            if decision != ConfirmationDecision::Allow {
                return Err(BrowserError::ActionDenied(description.to_owned()));
            }
        }
        Ok(())
    }

    async fn timed<T>(
        &self,
        description: &str,
        future: impl std::future::Future<Output = Result<T>>,
    ) -> Result<T> {
        tokio::time::timeout(self.action_timeout, future)
            .await
            .map_err(|_| BrowserError::Timeout(description.to_owned()))?
    }

    pub async fn open_page(&self, url: &str) -> Result<PageId> {
        self.authorize(Action::Navigate, &format!("open {url}"))
            .await?;
        self.validate_url(url)?;
        let page = self
            .timed("opening page", self.backend.open_page(url))
            .await?;
        self.backend
            .wait_for_load(page.clone(), self.load_timeout)
            .await?;
        Ok(page)
    }

    pub async fn close_page(&self, page: PageId) -> Result<()> {
        self.timed("closing page", self.backend.close_page(page))
            .await
    }

    pub async fn navigate(&self, page: PageId, url: &str) -> Result<()> {
        self.authorize(Action::Navigate, &format!("navigate to {url}"))
            .await?;
        self.validate_url(url)?;
        self.timed("navigating", self.backend.navigate(page.clone(), url))
            .await?;
        self.backend.wait_for_load(page, self.load_timeout).await
    }

    pub async fn extract_content(&self, page: PageId) -> Result<PageContent> {
        self.authorize(Action::Extract, "extract page content")
            .await?;
        self.timed(
            "extracting page content",
            self.backend.extract_content(page),
        )
        .await
    }

    pub async fn execute_script(&self, page: PageId, script: &str) -> Result<Value> {
        self.authorize(Action::ExecuteScript, "execute JavaScript")
            .await?;
        self.timed(
            "executing JavaScript",
            self.backend.execute_script(page, script),
        )
        .await
    }

    pub async fn screenshot(&self, page: PageId) -> Result<Vec<u8>> {
        self.authorize(Action::Screenshot, "capture page screenshot")
            .await?;
        self.timed("capturing screenshot", self.backend.screenshot(page))
            .await
    }

    pub async fn click(&self, page: PageId, selector: &str) -> Result<()> {
        self.authorize(Action::Click, &format!("click {selector}"))
            .await?;
        self.timed("clicking element", self.backend.click(page, selector))
            .await
    }

    pub async fn type_text(&self, page: PageId, selector: &str, text: &str) -> Result<()> {
        self.authorize(Action::Type, &format!("type into {selector}"))
            .await?;
        self.timed("typing text", self.backend.type_text(page, selector, text))
            .await
    }

    fn validate_url(&self, url: &str) -> Result<()> {
        let parsed =
            url::Url::parse(url).map_err(|error| BrowserError::InvalidUrl(error.to_string()))?;
        self.domain_policy.check(&parsed)?;
        if !self.domain_policy.allows_local_destinations()
            && DomainPolicy::rejects_local_destination(&parsed)
        {
            return Err(BrowserError::LocalDestination(url.to_owned()));
        }
        Ok(())
    }
}
