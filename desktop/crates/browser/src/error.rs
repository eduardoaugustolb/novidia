use std::net::IpAddr;

use thiserror::Error;

pub type Result<T> = std::result::Result<T, BrowserError>;

#[derive(Debug, Error)]
pub enum BrowserError {
    #[error("invalid URL: {0}")]
    InvalidUrl(String),

    #[error("URL is blocked by policy: {0}")]
    BlockedUrl(String),

    #[error("SSRF protection blocked local destination: {0}")]
    LocalDestination(String),

    #[error("domain is not allowed: {0}")]
    DomainNotAllowed(String),

    #[error("action requires confirmation: {0}")]
    ConfirmationRequired(String),

    #[error("action was denied: {0}")]
    ActionDenied(String),

    #[error("operation timed out: {0}")]
    Timeout(String),

    #[error("unsupported platform: {0}")]
    UnsupportedPlatform(String),

    #[error("browser backend error: {0}")]
    Backend(String),

    #[error("HTTP status {status}: {url}")]
    HttpStatus { status: u16, url: String },

    #[error("response is too large: {0} bytes")]
    ResponseTooLarge(u64),

    #[error("unsupported content type: {0}")]
    UnsupportedContentType(String),

    #[error("invalid response encoding: {0}")]
    InvalidEncoding(String),

    #[error("extraction failed: {0}")]
    Extraction(String),

    #[error("CDP protocol error: {0}")]
    Protocol(String),

    #[error("invalid CDP response: {0}")]
    InvalidResponse(String),

    #[error("desktop backend error: {0}")]
    Desktop(String),

    #[error("invalid tool arguments: {0}")]
    InvalidArguments(String),

    #[error(transparent)]
    Json(#[from] serde_json::Error),

    #[error(transparent)]
    Http(#[from] reqwest::Error),

    #[error(transparent)]
    WebSocket(#[from] tokio_tungstenite::tungstenite::Error),

    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
}

impl BrowserError {
    pub(crate) fn backend(message: impl Into<String>) -> Self {
        Self::Backend(message.into())
    }
}

pub(crate) fn is_local_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => {
            ip.is_private()
                || ip.is_loopback()
                || ip.is_link_local()
                || ip.is_broadcast()
                || ip.is_unspecified()
                || ip.is_multicast()
                || ip.octets()[0] == 0
                || ip.octets()[0] >= 224
        }
        IpAddr::V6(ip) => {
            ip.is_loopback()
                || ip.is_unspecified()
                || ip.is_multicast()
                || is_unique_local(&ip)
                || is_link_local(&ip)
        }
    }
}

fn is_unique_local(ip: &std::net::Ipv6Addr) -> bool {
    (ip.segments()[0] & 0xfe00) == 0xfc00
}

fn is_link_local(ip: &std::net::Ipv6Addr) -> bool {
    (ip.segments()[0] & 0xffc0) == 0xfe80
}
