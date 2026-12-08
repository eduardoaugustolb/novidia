use async_trait::async_trait;
use url::{Host, Url};

use crate::error::{BrowserError, Result};

/// A domain decision expressed by the host application.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DomainRule {
    Allow(String),
    Deny(String),
}

/// Allow/deny policy for outbound URLs.
///
/// Deny rules always win. A rule may be an exact host (`example.com`) or a
/// suffix (`.example.com`). An empty allow list means "no allow-list is
/// configured"; an empty deny list means "nothing is explicitly denied".
#[derive(Debug, Clone, Default)]
pub struct DomainPolicy {
    allow: Vec<String>,
    deny: Vec<String>,
    allow_local: bool,
}

impl DomainPolicy {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_rules(rules: impl IntoIterator<Item = DomainRule>) -> Self {
        let mut policy = Self::default();
        for rule in rules {
            match rule {
                DomainRule::Allow(host) => policy.allow.push(normalize_host(&host)),
                DomainRule::Deny(host) => policy.deny.push(normalize_host(&host)),
            }
        }
        policy
    }

    pub fn allow(mut self, host: impl Into<String>) -> Self {
        self.allow.push(normalize_host(&host.into()));
        self
    }

    pub fn deny(mut self, host: impl Into<String>) -> Self {
        self.deny.push(normalize_host(&host.into()));
        self
    }

    /// Permit loopback/private destinations. Disabled by default for SSRF safety.
    pub fn allow_local_destinations(mut self, allow: bool) -> Self {
        self.allow_local = allow;
        self
    }

    pub fn allows_local_destinations(&self) -> bool {
        self.allow_local
    }

    /// Check a parsed URL against the policy.
    pub fn check(&self, url: &Url) -> Result<()> {
        if url.scheme() != "http" && url.scheme() != "https" {
            return Err(BrowserError::InvalidUrl(format!(
                "unsupported URL scheme {:?}",
                url.scheme()
            )));
        }
        if !url.username().is_empty() || url.password().is_some() {
            return Err(BrowserError::BlockedUrl(
                "credentials embedded in URLs are not allowed".into(),
            ));
        }
        let host = url
            .host_str()
            .ok_or_else(|| BrowserError::InvalidUrl("URL has no host".into()))?
            .to_ascii_lowercase();
        if self.deny.iter().any(|rule| host_matches(&host, rule)) {
            return Err(BrowserError::DomainNotAllowed(host));
        }
        if !self.allow.is_empty() && !self.allow.iter().any(|rule| host_matches(&host, rule)) {
            return Err(BrowserError::DomainNotAllowed(host));
        }
        Ok(())
    }

    /// Return whether the URL's host is a literal local address.
    pub fn rejects_local_destination(url: &Url) -> bool {
        match url.host() {
            Some(Host::Ipv4(ip)) => crate::error::is_local_ip(ip.into()),
            Some(Host::Ipv6(ip)) => crate::error::is_local_ip(ip.into()),
            Some(Host::Domain(host)) => {
                let host = host.to_ascii_lowercase();
                host == "localhost"
                    || host.ends_with(".localhost")
                    || host.ends_with(".local")
                    || host.ends_with(".internal")
                    || host == "metadata.google.internal"
            }
            None => true,
        }
    }
}

fn normalize_host(host: &str) -> String {
    host.trim().trim_start_matches('*').to_ascii_lowercase()
}

fn host_matches(host: &str, rule: &str) -> bool {
    if rule.starts_with('.') {
        host == &rule[1..] || host.ends_with(rule)
    } else {
        host == rule
    }
}

/// Actions that may require explicit user approval.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Action {
    Navigate,
    Click,
    Type,
    Extract,
    ExecuteScript,
    Screenshot,
    Download,
    DeleteData,
    MoveMouse,
    ClickDesktop,
    TypeDesktop,
    KeyPress,
}

impl Action {
    pub fn is_destructive(self) -> bool {
        matches!(self, Self::DeleteData | Self::Download)
    }
}

/// Policy deciding which actions require confirmation.
#[derive(Debug, Clone)]
pub struct ActionPolicy {
    confirm_destructive: bool,
    confirm_all: bool,
    denied: Vec<Action>,
}

impl Default for ActionPolicy {
    fn default() -> Self {
        Self {
            confirm_destructive: true,
            confirm_all: false,
            denied: Vec::new(),
        }
    }
}

impl ActionPolicy {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn confirm_all(mut self, confirm: bool) -> Self {
        self.confirm_all = confirm;
        self
    }

    pub fn confirm_destructive(mut self, confirm: bool) -> Self {
        self.confirm_destructive = confirm;
        self
    }

    pub fn deny(mut self, action: Action) -> Self {
        self.denied.push(action);
        self
    }

    pub fn requires_confirmation(&self, action: Action) -> bool {
        !self.denied.contains(&action)
            && (self.confirm_all || (self.confirm_destructive && action.is_destructive()))
    }

    pub fn check_allowed(&self, action: Action) -> Result<()> {
        if self.denied.contains(&action) {
            return Err(BrowserError::ActionDenied(format!("{action:?}")));
        }
        Ok(())
    }
}

/// The host's answer to a confirmation request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConfirmationDecision {
    Allow,
    Deny,
}

/// Integration seam for approvals. The host can bridge this to its approval
/// registry; a default implementation denies actions that need confirmation.
#[async_trait]
pub trait ConfirmationHandler: Send + Sync {
    async fn confirm(&self, action: Action, description: &str) -> Result<ConfirmationDecision>;
}

/// A confirmation handler that always denies.
#[derive(Debug, Default, Clone, Copy)]
pub struct DenyConfirmation;

#[async_trait]
impl ConfirmationHandler for DenyConfirmation {
    async fn confirm(&self, action: Action, _description: &str) -> Result<ConfirmationDecision> {
        Err(BrowserError::ConfirmationRequired(format!(
            "{action:?} requires host confirmation"
        )))
    }
}

/// A confirmation handler that allows every action. Intended for trusted hosts.
#[derive(Debug, Default, Clone, Copy)]
pub struct AllowConfirmation;

#[async_trait]
impl ConfirmationHandler for AllowConfirmation {
    async fn confirm(&self, _action: Action, _description: &str) -> Result<ConfirmationDecision> {
        Ok(ConfirmationDecision::Allow)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deny_rules_win_over_allow_rules() {
        let policy = DomainPolicy::new()
            .allow("example.com")
            .deny("private.example.com");
        assert!(
            policy
                .check(&Url::parse("https://example.com/a").unwrap())
                .is_ok()
        );
        assert!(matches!(
            policy.check(&Url::parse("https://private.example.com/a").unwrap()),
            Err(BrowserError::DomainNotAllowed(_))
        ));
    }

    #[test]
    fn suffix_rules_match_subdomains() {
        let policy = DomainPolicy::new().allow(".example.com");
        assert!(
            policy
                .check(&Url::parse("https://docs.example.com").unwrap())
                .is_ok()
        );
        assert!(
            policy
                .check(&Url::parse("https://example.org").unwrap())
                .is_err()
        );
    }
}
