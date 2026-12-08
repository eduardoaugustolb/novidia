use std::time::Duration;

use reqwest::header::HeaderMap;
use reqwest::{Client, Response, StatusCode};
use serde_json::Value;

use crate::error::{LlmError, LlmResult};

/// Statuses the local proxy treats as transient and worth retrying.
const RETRYABLE_STATUSES: [u16; 2] = [429, 529];

/// Short bounded backoff applied to transient upstream failures.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RetryPolicy {
    /// Maximum number of retries after the first attempt.
    pub max_retries: u32,
    /// Delay before the first retry.
    pub initial_delay: Duration,
    /// Upper bound of the exponential delay.
    pub max_delay: Duration,
}

impl Default for RetryPolicy {
    fn default() -> Self {
        Self {
            max_retries: 3,
            initial_delay: Duration::from_millis(200),
            max_delay: Duration::from_secs(2),
        }
    }
}

impl RetryPolicy {
    pub fn none() -> Self {
        Self {
            max_retries: 0,
            ..Self::default()
        }
    }

    pub fn with_max_retries(mut self, max_retries: u32) -> Self {
        self.max_retries = max_retries;
        self
    }

    pub fn with_initial_delay(mut self, delay: Duration) -> Self {
        self.initial_delay = delay;
        self
    }

    fn delay_for(&self, attempt: u32) -> Duration {
        let factor = 1u32.checked_shl(attempt.min(16)).unwrap_or(u32::MAX);
        self.initial_delay
            .saturating_mul(factor)
            .min(self.max_delay)
    }
}

/// Timeouts and retry behavior shared by every adapter.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AdapterConfig {
    /// Timeout waiting for the response headers.
    pub timeout: Duration,
    /// Optional timeout waiting for the next chunk of a stream.
    pub stream_idle_timeout: Option<Duration>,
    pub retry: RetryPolicy,
}

impl Default for AdapterConfig {
    fn default() -> Self {
        Self {
            timeout: Duration::from_secs(60),
            stream_idle_timeout: None,
            retry: RetryPolicy::default(),
        }
    }
}

impl AdapterConfig {
    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }

    pub fn with_stream_idle_timeout(mut self, timeout: Option<Duration>) -> Self {
        self.stream_idle_timeout = timeout;
        self
    }

    pub fn with_retry(mut self, retry: RetryPolicy) -> Self {
        self.retry = retry;
        self
    }
}

/// Joins a base URL with an API path, avoiding duplicated slashes or `/v1` prefixes.
pub fn endpoint(base_url: &str, path: &str) -> String {
    let base = base_url.trim_end_matches('/');
    let path = path.trim_start_matches('/');
    if base.ends_with("/v1") && (path == "v1" || path.starts_with("v1/")) {
        let rest = path.strip_prefix("v1").unwrap_or(path).trim_start_matches('/');
        if rest.is_empty() {
            return base.to_owned();
        }
        return format!("{base}/{rest}");
    }
    format!("{base}/{path}")
}

/// Builds a client whose connection setup respects the adapter timeout.
pub fn build_client(config: &AdapterConfig) -> LlmResult<Client> {
    Client::builder()
        .connect_timeout(config.timeout)
        .pool_idle_timeout(Duration::from_secs(90))
        .build()
        .map_err(|error| LlmError::config("http", format!("cannot build HTTP client: {error}")))
}

/// Sends a JSON request, retrying transient `429`/`529` responses.
pub async fn post_json(
    client: &Client,
    adapter: &str,
    url: &str,
    headers: &HeaderMap,
    body: &Value,
    config: &AdapterConfig,
) -> LlmResult<Response> {
    let mut attempt = 0;
    loop {
        let response = tokio::time::timeout(
            config.timeout,
            client.post(url).headers(headers.clone()).json(body).send(),
        )
        .await
        .map_err(|_| LlmError::timeout(adapter, config.timeout))?
        .map_err(|error| LlmError::transport(adapter, error))?;

        if RETRYABLE_STATUSES.contains(&response.status().as_u16())
            && attempt < config.retry.max_retries
        {
            let delay = retry_delay(&response, config.retry.delay_for(attempt));
            drop(response);
            tokio::time::sleep(delay).await;
            attempt += 1;
            continue;
        }
        return Ok(response);
    }
}

/// Sends a GET request, retrying transient `429`/`529` responses.
pub async fn get_json(
    client: &Client,
    adapter: &str,
    url: &str,
    headers: &HeaderMap,
    config: &AdapterConfig,
) -> LlmResult<Response> {
    let mut attempt = 0;
    loop {
        let response = tokio::time::timeout(
            config.timeout,
            client.get(url).headers(headers.clone()).send(),
        )
        .await
        .map_err(|_| LlmError::timeout(adapter, config.timeout))?
        .map_err(|error| LlmError::transport(adapter, error))?;

        if RETRYABLE_STATUSES.contains(&response.status().as_u16())
            && attempt < config.retry.max_retries
        {
            let delay = retry_delay(&response, config.retry.delay_for(attempt));
            drop(response);
            tokio::time::sleep(delay).await;
            attempt += 1;
            continue;
        }
        return Ok(response);
    }
}

fn retry_delay(response: &Response, fallback: Duration) -> Duration {
    let header = response
        .headers()
        .get(reqwest::header::RETRY_AFTER)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.trim().parse::<u64>().ok());
    match header {
        Some(seconds) => Duration::from_secs(seconds),
        None => fallback,
    }
}

/// Converts a non-success response into an error carrying a useful message.
pub async fn ensure_success(adapter: &str, response: Response) -> LlmResult<Response> {
    if response.status().is_success() {
        return Ok(response);
    }
    let status = response.status();
    let body = response.text().await.unwrap_or_default();
    let message = extract_error_message(&body)
        .or_else(|| {
            let trimmed = body.trim();
            (!trimmed.is_empty()).then(|| trimmed.to_owned())
        })
        .unwrap_or_else(|| default_status_message(status));
    Err(LlmError::HttpStatus {
        adapter: adapter.to_owned(),
        status: status.as_u16(),
        message,
    })
}

fn default_status_message(status: StatusCode) -> String {
    status
        .canonical_reason()
        .map(str::to_owned)
        .unwrap_or_else(|| "unknown status".to_owned())
}

/// Extracts the most useful message out of a provider error body.
pub fn extract_error_message(body: &str) -> Option<String> {
    let value: Value = serde_json::from_str(body).ok()?;
    let error = value.get("error");
    if let Some(message) = error
        .and_then(|error| error.get("message"))
        .and_then(Value::as_str)
    {
        return Some(message.to_owned());
    }
    if let Some(message) = error.and_then(Value::as_str) {
        return Some(message.to_owned());
    }
    if let Some(message) = value.get("message").and_then(Value::as_str) {
        return Some(message.to_owned());
    }
    if let Some(message) = value.get("detail").and_then(Value::as_str) {
        return Some(message.to_owned());
    }
    None
}

#[cfg(test)]
mod tests {
    use super::endpoint;

    #[test]
    fn endpoint_joins_without_duplicate_slashes_or_v1() {
        assert_eq!(
            endpoint("http://127.0.0.1:8788", "/v1/models"),
            "http://127.0.0.1:8788/v1/models"
        );
        assert_eq!(
            endpoint("http://127.0.0.1:8788/", "/v1/models"),
            "http://127.0.0.1:8788/v1/models"
        );
        assert_eq!(
            endpoint("http://127.0.0.1:8788/v1", "/v1/models"),
            "http://127.0.0.1:8788/v1/models"
        );
        assert_eq!(
            endpoint("http://127.0.0.1:8788/v1/", "/v1/chat/completions"),
            "http://127.0.0.1:8788/v1/chat/completions"
        );
    }
}
