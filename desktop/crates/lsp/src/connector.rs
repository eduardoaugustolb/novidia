use std::collections::HashMap;
use std::path::PathBuf;
use std::time::Duration;

use async_trait::async_trait;
use reqwest::header::{HeaderMap, HeaderName, HeaderValue};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use thiserror::Error;

#[derive(Debug, Error)]
pub enum ConnectorError {
    #[error("connector request failed: {0}")]
    Request(#[source] reqwest::Error),
    #[error("connector response was invalid: {0}")]
    InvalidResponse(String),
    #[error("connector file operation failed: {0}")]
    Io(#[source] std::io::Error),
    #[error("connector configuration is invalid: {0}")]
    Configuration(String),
}

#[derive(Clone, Debug, Default)]
pub struct ConnectorRequest {
    pub query: Option<String>,
    pub cursor: Option<String>,
    pub page_size: Option<usize>,
    pub parameters: HashMap<String, String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ConnectorPage {
    pub items: Vec<Value>,
    pub next_cursor: Option<String>,
}

#[async_trait]
pub trait Connector: Send + Sync {
    fn name(&self) -> &str;
    async fn fetch(&self, request: ConnectorRequest) -> Result<ConnectorPage, ConnectorError>;
}

#[derive(Clone, Debug)]
pub struct Redactor {
    secrets: Vec<String>,
    sensitive_keys: Vec<String>,
}

impl Default for Redactor {
    fn default() -> Self {
        Self {
            secrets: Vec::new(),
            sensitive_keys: [
                "authorization",
                "cookie",
                "password",
                "secret",
                "token",
                "api_key",
                "apikey",
            ]
            .into_iter()
            .map(str::to_owned)
            .collect(),
        }
    }
}

impl Redactor {
    pub fn new(secrets: impl IntoIterator<Item = impl Into<String>>) -> Self {
        Self {
            secrets: secrets
                .into_iter()
                .map(Into::into)
                .filter(|value| !value.is_empty())
                .collect(),
            ..Self::default()
        }
    }

    pub fn with_sensitive_key(mut self, key: impl Into<String>) -> Self {
        self.sensitive_keys.push(key.into().to_ascii_lowercase());
        self
    }

    pub fn redact_text(&self, text: &str) -> String {
        let mut result = text.to_owned();
        for secret in &self.secrets {
            result = result.replace(secret, "[REDACTED]");
        }
        result
    }

    pub fn redact_value(&self, value: &Value) -> Value {
        match value {
            Value::String(text) => Value::String(self.redact_text(text)),
            Value::Array(items) => {
                Value::Array(items.iter().map(|item| self.redact_value(item)).collect())
            }
            Value::Object(fields) => Value::Object(
                fields
                    .iter()
                    .map(|(key, value)| {
                        let sensitive = self
                            .sensitive_keys
                            .iter()
                            .any(|candidate| candidate == &key.to_ascii_lowercase());
                        (
                            key.clone(),
                            if sensitive {
                                Value::String("[REDACTED]".into())
                            } else {
                                self.redact_value(value)
                            },
                        )
                    })
                    .collect(),
            ),
            other => other.clone(),
        }
    }
}

#[derive(Clone)]
pub struct HttpConnector {
    name: String,
    url: String,
    headers: HeaderMap,
    parameters: HashMap<String, String>,
    client: reqwest::Client,
    redactor: Redactor,
}

impl HttpConnector {
    pub fn new(name: impl Into<String>, url: impl Into<String>) -> Result<Self, ConnectorError> {
        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs(30))
            .build()
            .map_err(ConnectorError::Request)?;
        Ok(Self {
            name: name.into(),
            url: url.into(),
            headers: HeaderMap::new(),
            parameters: HashMap::new(),
            client,
            redactor: Redactor::default(),
        })
    }

    pub fn with_header(mut self, name: &str, value: &str) -> Result<Self, ConnectorError> {
        let name = HeaderName::from_bytes(name.as_bytes())
            .map_err(|_| ConnectorError::Configuration(format!("invalid header name: {name}")))?;
        let value = HeaderValue::from_str(value).map_err(|_| {
            ConnectorError::Configuration(format!("invalid header value for {name}"))
        })?;
        self.headers.insert(name, value);
        Ok(self)
    }

    pub fn with_parameter(mut self, name: impl Into<String>, value: impl Into<String>) -> Self {
        self.parameters.insert(name.into(), value.into());
        self
    }

    pub fn with_redactor(mut self, redactor: Redactor) -> Self {
        self.redactor = redactor;
        self
    }
}

#[async_trait]
impl Connector for HttpConnector {
    fn name(&self) -> &str {
        &self.name
    }

    async fn fetch(&self, request: ConnectorRequest) -> Result<ConnectorPage, ConnectorError> {
        let mut query = self.parameters.clone();
        if let Some(value) = request.query {
            query.insert("q".into(), value);
        }
        if let Some(value) = request.cursor {
            query.insert("cursor".into(), value);
        }
        if let Some(value) = request.page_size {
            query.insert("limit".into(), value.to_string());
        }
        let response = self
            .client
            .get(&self.url)
            .headers(self.headers.clone())
            .query(&query)
            .send()
            .await
            .map_err(ConnectorError::Request)?;
        let status = response.status();
        if !status.is_success() {
            return Err(ConnectorError::InvalidResponse(format!(
                "HTTP status {status}"
            )));
        }
        let body: Value = response.json().await.map_err(ConnectorError::Request)?;
        let items = body
            .get("items")
            .cloned()
            .or_else(|| body.get("data").cloned())
            .unwrap_or(body.clone());
        let items = if let Value::Array(items) = items {
            items
        } else {
            return Err(ConnectorError::InvalidResponse(
                "expected an items array".into(),
            ));
        };
        let next_cursor = body
            .get("next_cursor")
            .or_else(|| body.get("nextCursor"))
            .or_else(|| body.get("cursor"))
            .and_then(Value::as_str)
            .map(str::to_owned);
        Ok(ConnectorPage {
            items: items
                .into_iter()
                .map(|item| self.redactor.redact_value(&item))
                .collect(),
            next_cursor,
        })
    }
}

#[derive(Clone)]
pub struct LocalFileConnector {
    name: String,
    path: PathBuf,
    redactor: Redactor,
}

impl LocalFileConnector {
    pub fn new(name: impl Into<String>, path: impl Into<PathBuf>) -> Self {
        Self {
            name: name.into(),
            path: path.into(),
            redactor: Redactor::default(),
        }
    }

    pub fn with_redactor(mut self, redactor: Redactor) -> Self {
        self.redactor = redactor;
        self
    }
}

#[async_trait]
impl Connector for LocalFileConnector {
    fn name(&self) -> &str {
        &self.name
    }

    async fn fetch(&self, request: ConnectorRequest) -> Result<ConnectorPage, ConnectorError> {
        let content = tokio::fs::read_to_string(&self.path)
            .await
            .map_err(ConnectorError::Io)?;
        let all: Vec<Value> = content
            .lines()
            .map(|line| Value::String(self.redactor.redact_text(line)))
            .collect();
        let page_size = request.page_size.unwrap_or(100).max(1);
        let start = request
            .cursor
            .and_then(|cursor| cursor.parse::<usize>().ok())
            .unwrap_or(0);
        if start > all.len() {
            return Err(ConnectorError::InvalidResponse(
                "cursor is beyond the end of the file".into(),
            ));
        }
        let end = start.saturating_add(page_size).min(all.len());
        let items = all[start..end].to_vec();
        let next_cursor = (end < all.len()).then(|| end.to_string());
        Ok(ConnectorPage { items, next_cursor })
    }
}
