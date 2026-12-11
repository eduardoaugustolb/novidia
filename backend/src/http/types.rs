//! Tipos HTTP agnósticos de framework — a camada de servidor (axum) traduz
//! de/para estas estruturas; o restante do backend não conhece axum.

use crate::proxy::signal::AbortSignal;
use futures::Stream;
use serde_json::Value;
use std::pin::Pin;

pub type ByteStream = Pin<Box<dyn Stream<Item = Result<Vec<u8>, String>> + Send>>;

#[derive(Debug, Clone)]
pub struct HttpRequest {
    pub method: String,
    pub url: String,
    pub path: String,
    pub query: Vec<(String, String)>,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
    pub signal: AbortSignal,
}

impl HttpRequest {
    pub fn header(&self, name: &str) -> Option<String> {
        self.headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.clone())
    }
    pub fn has_header(&self, name: &str) -> bool {
        self.headers.iter().any(|(k, _)| k.eq_ignore_ascii_case(name))
    }
    pub fn query_param(&self, name: &str) -> Option<String> {
        self.query.iter().find(|(k, _)| k == name).map(|(_, v)| v.clone())
    }
    pub fn json(&self) -> Result<Value, String> {
        serde_json::from_slice(&self.body).map_err(|e| e.to_string())
    }
    pub fn text(&self) -> String {
        String::from_utf8_lossy(&self.body).into_owned()
    }
    pub fn origin(&self) -> Option<String> {
        self.header("origin")
    }
    pub fn hostname(&self) -> String {
        url::Url::parse(&self.url)
            .ok()
            .and_then(|u| u.host_str().map(|s| s.to_string()))
            .unwrap_or_default()
    }
    pub fn url_origin(&self) -> String {
        url::Url::parse(&self.url)
            .map(|u| u.origin().ascii_serialization())
            .unwrap_or_default()
    }
}

pub enum ResponseBody {
    Bytes(Vec<u8>),
    Stream(ByteStream),
    Empty,
}

pub struct HttpResponse {
    pub status: i64,
    pub headers: Vec<(String, String)>,
    pub body: ResponseBody,
}

impl HttpResponse {
    pub fn new(status: i64, body: ResponseBody) -> Self {
        HttpResponse { status, headers: Vec::new(), body }
    }
    pub fn json_value(status: i64, value: &Value) -> Self {
        let mut resp = HttpResponse::new(
            status,
            ResponseBody::Bytes(serde_json::to_string(value).unwrap_or_default().into_bytes()),
        );
        resp.headers.push(("content-type".to_string(), "application/json".to_string()));
        resp
    }
    pub fn json_error(status: i64, body: Value) -> Self {
        Self::json_value(status, &body)
    }
    pub fn with_header(mut self, name: &str, value: &str) -> Self {
        self.headers.push((name.to_string(), value.to_string()));
        self
    }
    pub fn with_headers(mut self, extra: &[(String, String)]) -> Self {
        self.headers.extend(extra.iter().cloned());
        self
    }
    pub fn no_store(self) -> Self {
        self.with_header("cache-control", "no-store")
    }
    pub fn text(status: i64, text: &str) -> Self {
        HttpResponse::new(status, ResponseBody::Bytes(text.as_bytes().to_vec()))
    }
    pub fn stream(status: i64, stream: ByteStream, headers: Vec<(String, String)>) -> Self {
        HttpResponse { status, headers, body: ResponseBody::Stream(stream) }
    }
}
