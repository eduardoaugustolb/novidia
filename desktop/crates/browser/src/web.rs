use std::path::{Path, PathBuf};
use std::time::Duration;

use futures_util::StreamExt;
use reqwest::header::{ACCEPT, CONTENT_LENGTH, CONTENT_TYPE, LOCATION, USER_AGENT};
use reqwest::{StatusCode, redirect};
use scraper::{Html, Selector};
use serde::Serialize;
use tokio::io::AsyncWriteExt;
use url::Url;

use crate::error::{BrowserError, Result};
use crate::policy::DomainPolicy;

/// The decoded representation of a fetched response.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum ContentKind {
    Html,
    Text,
}

/// Text extracted from a fetched document.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ExtractedContent {
    pub title: Option<String>,
    pub text: String,
    pub markdown: String,
}

/// A bounded HTTP fetch result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct WebFetchResult {
    pub url: String,
    pub status_code: u16,
    pub content_type: Option<String>,
    pub kind: ContentKind,
    pub content: ExtractedContent,
    pub bytes: usize,
    pub truncated: bool,
    pub redirects: usize,
}

/// Transport and content limits for [`WebFetcher`].
#[derive(Debug, Clone)]
pub struct FetchLimits {
    pub timeout: Duration,
    pub max_bytes: u64,
    pub max_redirects: usize,
    pub user_agent: String,
    pub max_markdown_chars: usize,
}

impl Default for FetchLimits {
    fn default() -> Self {
        Self {
            timeout: Duration::from_secs(30),
            max_bytes: 8 * 1024 * 1024,
            max_redirects: 5,
            user_agent: "novidia-browser/0.1 (+https://localhost)".into(),
            max_markdown_chars: 200_000,
        }
    }
}

/// Anonymous HTTP(S) downloader with SSRF protection and bounded responses.
#[derive(Debug, Clone)]
pub struct WebFetcher {
    client: reqwest::Client,
    limits: FetchLimits,
    policy: DomainPolicy,
}

impl WebFetcher {
    pub fn new(limits: FetchLimits, policy: DomainPolicy) -> Result<Self> {
        let client = reqwest::Client::builder()
            .redirect(redirect::Policy::none())
            .timeout(limits.timeout)
            .connect_timeout(limits.timeout.min(Duration::from_secs(10)))
            .user_agent(limits.user_agent.clone())
            .build()?;
        Ok(Self {
            client,
            limits,
            policy,
        })
    }

    pub fn with_defaults() -> Result<Self> {
        Self::new(FetchLimits::default(), DomainPolicy::new())
    }

    pub fn policy(&self) -> &DomainPolicy {
        &self.policy
    }

    pub fn limits(&self) -> &FetchLimits {
        &self.limits
    }

    /// Fetch and decode a URL.
    pub async fn fetch(&self, input: &str) -> Result<WebFetchResult> {
        let mut current = self.validate_url(input)?;
        let mut redirects = 0usize;

        loop {
            let response = self
                .client
                .get(current.clone())
                .header(USER_AGENT, &self.limits.user_agent)
                .header(
                    ACCEPT,
                    "text/html,application/xhtml+xml,text/*;q=0.9,application/json;q=0.8",
                )
                .send()
                .await?;

            let status = response.status();
            if is_redirect(status) {
                if redirects >= self.limits.max_redirects {
                    return Err(BrowserError::Backend(format!(
                        "exceeded maximum of {} redirects",
                        self.limits.max_redirects
                    )));
                }
                let location = response
                    .headers()
                    .get(LOCATION)
                    .and_then(|value| value.to_str().ok())
                    .ok_or_else(|| {
                        BrowserError::Backend(format!(
                            "redirect response HTTP {status} has no Location header"
                        ))
                    })?
                    .to_owned();
                let next = current
                    .join(&location)
                    .map_err(|error| BrowserError::InvalidUrl(error.to_string()))?;
                current = self.validate_url(next.as_str())?;
                redirects += 1;
                continue;
            }

            if !status.is_success() {
                return Err(BrowserError::HttpStatus {
                    status: status.as_u16(),
                    url: current.to_string(),
                });
            }

            let content_type = response
                .headers()
                .get(CONTENT_TYPE)
                .and_then(|value| value.to_str().ok())
                .map(str::to_owned);
            let kind = classify_content_type(content_type.as_deref()).ok_or_else(|| {
                BrowserError::UnsupportedContentType(
                    content_type.clone().unwrap_or_else(|| "unknown".into()),
                )
            })?;

            if let Some(declared) = response
                .headers()
                .get(CONTENT_LENGTH)
                .and_then(|value| value.to_str().ok())
                .and_then(|value| value.parse::<u64>().ok())
            {
                if declared > self.limits.max_bytes {
                    return Err(BrowserError::ResponseTooLarge(declared));
                }
            }

            let mut stream = response.bytes_stream();
            let mut bytes = Vec::new();
            let mut truncated = false;
            while let Some(chunk) = stream.next().await {
                let chunk = chunk?;
                let remaining = self.limits.max_bytes.saturating_sub(bytes.len() as u64);
                if chunk.len() as u64 > remaining {
                    bytes.extend_from_slice(&chunk[..remaining as usize]);
                    truncated = true;
                    break;
                }
                bytes.extend_from_slice(&chunk);
            }

            let source = String::from_utf8_lossy(&bytes).into_owned();
            let content = if kind == ContentKind::Html {
                extract_html(&source, self.limits.max_markdown_chars)
            } else {
                ExtractedContent {
                    title: None,
                    text: source.clone(),
                    markdown: source,
                }
            };

            return Ok(WebFetchResult {
                url: current.to_string(),
                status_code: status.as_u16(),
                content_type,
                kind,
                content,
                bytes: bytes.len(),
                truncated,
                redirects,
            });
        }
    }

    /// Download a URL to a local file, enforcing the same limits as [`fetch`].
    pub async fn download(&self, input: &str, destination: impl AsRef<Path>) -> Result<PathBuf> {
        let mut current = self.validate_url(input)?;
        let mut redirects = 0usize;
        loop {
            let response = self.client.get(current.clone()).send().await?;
            let status = response.status();
            if is_redirect(status) {
                if redirects >= self.limits.max_redirects {
                    return Err(BrowserError::Backend("redirect limit exceeded".into()));
                }
                let location = response
                    .headers()
                    .get(LOCATION)
                    .and_then(|value| value.to_str().ok())
                    .ok_or_else(|| BrowserError::Backend("redirect has no Location".into()))?;
                let next = current
                    .join(location)
                    .map_err(|error| BrowserError::InvalidUrl(error.to_string()))?;
                current = self.validate_url(next.as_str())?;
                redirects += 1;
                continue;
            }
            if !status.is_success() {
                return Err(BrowserError::HttpStatus {
                    status: status.as_u16(),
                    url: current.to_string(),
                });
            }
            if let Some(declared) = response
                .headers()
                .get(CONTENT_LENGTH)
                .and_then(|value| value.to_str().ok())
                .and_then(|value| value.parse::<u64>().ok())
            {
                if declared > self.limits.max_bytes {
                    return Err(BrowserError::ResponseTooLarge(declared));
                }
            }
            let destination = destination.as_ref().to_path_buf();
            if let Some(parent) = destination.parent() {
                tokio::fs::create_dir_all(parent).await?;
            }
            let mut file = tokio::fs::File::create(&destination).await?;
            let mut stream = response.bytes_stream();
            let mut total = 0u64;
            while let Some(chunk) = stream.next().await {
                let chunk = chunk?;
                total += chunk.len() as u64;
                if total > self.limits.max_bytes {
                    return Err(BrowserError::ResponseTooLarge(total));
                }
                file.write_all(&chunk).await?;
            }
            file.flush().await?;
            return Ok(destination);
        }
    }

    fn validate_url(&self, input: &str) -> Result<Url> {
        if input.len() > 4096 {
            return Err(BrowserError::InvalidUrl(
                "URL exceeds 4096 characters".into(),
            ));
        }
        let url = Url::parse(input).map_err(|error| BrowserError::InvalidUrl(error.to_string()))?;
        self.policy.check(&url)?;
        if !self.policy.allows_local_destinations() && DomainPolicy::rejects_local_destination(&url)
        {
            return Err(BrowserError::LocalDestination(url.to_string()));
        }
        Ok(url)
    }
}

fn is_redirect(status: StatusCode) -> bool {
    matches!(
        status,
        StatusCode::MOVED_PERMANENTLY
            | StatusCode::FOUND
            | StatusCode::SEE_OTHER
            | StatusCode::TEMPORARY_REDIRECT
            | StatusCode::PERMANENT_REDIRECT
    )
}

/// Classify a `Content-Type` header into a decodable body kind.
pub fn classify_content_type(content_type: Option<&str>) -> Option<ContentKind> {
    let mime = content_type?
        .split(';')
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    if mime == "text/html" || mime == "application/xhtml+xml" {
        Some(ContentKind::Html)
    } else if mime.starts_with("text/")
        || mime == "application/json"
        || mime == "application/xml"
        || mime.ends_with("+json")
        || mime.ends_with("+xml")
    {
        Some(ContentKind::Text)
    } else {
        None
    }
}

/// Extract readable text, Markdown, and the document title from HTML.
pub fn extract_html(html: &str, max_markdown_chars: usize) -> ExtractedContent {
    let document = Html::parse_document(&strip_non_visible_elements(html));
    let title_selector = Selector::parse("title").ok();
    let title = title_selector.as_ref().and_then(|selector| {
        document
            .select(selector)
            .next()
            .map(|element| element.text().collect::<String>())
            .map(|text| text.trim().to_owned())
            .filter(|text| !text.is_empty())
    });

    let body_selector = Selector::parse("body").ok();
    let text = html2text::from_read(strip_non_visible_elements(html).as_bytes(), 4096)
        .map(|value| value.split_whitespace().collect::<Vec<_>>().join(" "))
        .unwrap_or_default();

    let markdown = body_selector
        .as_ref()
        .and_then(|selector| document.select(selector).next())
        .map(element_to_markdown)
        .unwrap_or_default();
    let markdown = normalize_markdown(&markdown, max_markdown_chars);

    ExtractedContent {
        title,
        text,
        markdown,
    }
}

fn element_to_markdown(element: scraper::ElementRef<'_>) -> String {
    use scraper::ElementRef;

    fn children_markdown(element: ElementRef<'_>) -> String {
        element
            .child_elements()
            .map(element_to_markdown)
            .collect::<Vec<_>>()
            .join("\n")
    }

    fn plain(element: ElementRef<'_>) -> String {
        element
            .text()
            .collect::<Vec<_>>()
            .join(" ")
            .trim()
            .to_owned()
    }

    let name = element.value().name().to_ascii_lowercase();
    let content = match name.as_str() {
        "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
            let level = name[1..].parse::<usize>().unwrap_or(1);
            format!("{} {}", "#".repeat(level), plain(element))
        }
        "p" | "div" | "section" | "article" | "main" | "header" | "footer" | "body" => {
            let inner = children_markdown(element);
            if inner.is_empty() {
                plain(element)
            } else {
                inner
            }
        }
        "ul" | "ol" => children_markdown(element),
        "li" => {
            let text = plain(element);
            format!("- {text}")
        }
        "a" => {
            let text = plain(element);
            match element.attr("href") {
                Some(href) => format!("[{text}]({href})"),
                None => text,
            }
        }
        "strong" | "b" => format!("**{}**", plain(element)),
        "em" | "i" => format!("*{}*", plain(element)),
        "code" => format!("`{}`", plain(element)),
        "pre" => format!("```\n{}\n```", plain(element)),
        "blockquote" => plain(element)
            .lines()
            .map(|line| format!("> {line}"))
            .collect::<Vec<_>>()
            .join("\n"),
        "hr" => "---".to_owned(),
        "br" => "\n".to_owned(),
        "table" => {
            let mut rows = Vec::new();
            if let (Ok(row_selector), Ok(cell_selector)) =
                (Selector::parse("tr"), Selector::parse("th, td"))
            {
                for row in element.select(&row_selector) {
                    let cells = row
                        .select(&cell_selector)
                        .map(|cell| plain(cell))
                        .collect::<Vec<_>>();
                    if !cells.is_empty() {
                        rows.push(format!("| {} |", cells.join(" | ")));
                    }
                }
            }
            rows.join("\n")
        }
        "script" | "style" | "noscript" | "template" => String::new(),
        _ => {
            let inner = children_markdown(element);
            if inner.is_empty() {
                plain(element)
            } else {
                inner
            }
        }
    };
    content.trim().to_owned()
}

fn strip_non_visible_elements(html: &str) -> String {
    let lower = html.to_ascii_lowercase();
    let mut output = String::with_capacity(html.len());
    let mut cursor = 0usize;
    while cursor < html.len() {
        let next = lower[cursor..]
            .find('<')
            .map(|offset| cursor + offset)
            .unwrap_or(html.len());
        output.push_str(&html[cursor..next]);
        if next >= html.len() {
            break;
        }
        let tag_start = next;
        let mut tag_end = next + 1;
        while tag_end < html.len() && html.as_bytes()[tag_end] != b'>' {
            tag_end += 1;
        }
        if tag_end >= html.len() {
            output.push_str(&html[tag_start..]);
            break;
        }
        let tag = &lower[tag_start..=tag_end];
        let element = ["script", "style", "noscript", "template"]
            .into_iter()
            .find(|name| {
                tag.starts_with(&format!("<{name}"))
                    || tag.starts_with(&format!("<{name} "))
                    || tag.starts_with(&format!("<{name}\t"))
                    || tag.starts_with(&format!("<{name}\n"))
            });
        cursor = tag_end + 1;
        if let Some(name) = element {
            let closing = format!("</{name}");
            if let Some(offset) = lower[cursor..].find(&closing) {
                cursor += offset;
                if let Some(end) = lower[cursor..].find('>') {
                    cursor += end + 1;
                }
            }
            continue;
        }
        output.push_str(&html[tag_start..=tag_end]);
    }
    output
}

fn normalize_markdown(value: &str, max_chars: usize) -> String {
    let trimmed = value.trim();
    if trimmed.chars().count() <= max_chars {
        return trimmed.to_owned();
    }
    let mut output: String = trimmed.chars().take(max_chars).collect();
    output.push_str("\n\n(content truncated)");
    output
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_title_text_and_markdown() {
        let html = "<html><head><title> Example </title></head><body><h1>Hello</h1><p>World</p><script>bad()</script></body></html>";
        let extracted = extract_html(html, 10_000);
        assert_eq!(extracted.title.as_deref(), Some("Example"));
        assert!(extracted.text.contains("Hello"));
        assert!(extracted.text.contains("World"));
        assert!(!extracted.text.contains("bad()"));
        assert!(extracted.markdown.contains("# Hello"));
    }
}
