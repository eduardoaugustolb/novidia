use std::io::{BufRead, BufReader};
use std::time::Duration;

use serde_json::Value;

use crate::api::models;

/// Cliente do host local do harness (o processo `novidia serve`).
#[derive(Clone)]
pub struct HostClient {
    base: String,
    token: Option<String>,
    http: reqwest::blocking::Client,
}

#[derive(Debug, Clone)]
pub struct HostSession {
    pub id: String,
    pub title: String,
    pub model: String,
    pub status: String,
    pub updated_at: String,
}

#[derive(Debug, Clone)]
pub struct HostMessage {
    pub role: String,
    pub text: String,
}

/// Aprovação de tool pendente.
#[derive(Debug, Clone)]
pub struct HostApproval {
    pub id: String,
    pub tool: String,
    pub arguments: String,
}

/// Evento recebido do stream SSE do host.
#[derive(Debug, Clone)]
pub struct HostEvent {
    pub kind: String,
    pub data: Value,
}

impl HostClient {
    pub fn new(base: impl Into<String>) -> Self {
        let base = base.into();
        let endpoint = discover_endpoint();
        let token = std::env::var("NOVIDIA_HOST_TOKEN").ok().or(endpoint.token);
        let http = reqwest::blocking::Client::builder()
            .timeout(Duration::from_secs(10))
            .build()
            .expect("falha ao criar o cliente HTTP do host");
        Self { base, token, http }
    }

    pub fn base(&self) -> &str {
        &self.base
    }

    fn request(
        &self,
        method: reqwest::Method,
        path: &str,
        body: Option<Value>,
    ) -> Result<Value, String> {
        let url = format!("{}{}", self.base, path);
        let mut request = self.http.request(method, &url);
        if let Some(token) = &self.token {
            request = request.header("authorization", format!("Bearer {}", token));
        }
        if let Some(body) = body {
            request = request
                .header("content-type", "application/json")
                .body(serde_json::to_vec(&body).map_err(|error| error.to_string())?);
        }
        let response = request.send().map_err(|error| error.to_string())?;
        let status = response.status();
        let payload = response.json::<Value>().unwrap_or(Value::Null);
        if !status.is_success() {
            let message = payload
                .get("error")
                .and_then(|error| error.get("message"))
                .and_then(|message| message.as_str())
                .unwrap_or("falha na comunicação com o host");
            return Err(message.to_string());
        }
        Ok(payload)
    }

    pub fn health(&self) -> Result<(), String> {
        self.request(reqwest::Method::GET, "/health", None)
            .map(|_| ())
    }

    pub fn sessions(&self) -> Result<Vec<HostSession>, String> {
        let payload = self.request(reqwest::Method::GET, "/sessions", None)?;
        let items = payload
            .get("sessions")
            .and_then(|value| value.as_array())
            .cloned()
            .unwrap_or_default();
        Ok(items
            .into_iter()
            .map(|item| HostSession {
                id: item
                    .get("id")
                    .and_then(|value| value.as_str())
                    .unwrap_or_default()
                    .to_string(),
                title: item
                    .get("title")
                    .and_then(|value| value.as_str())
                    .unwrap_or("Sessão sem título")
                    .to_string(),
                model: item
                    .get("model")
                    .and_then(|value| value.as_str())
                    .unwrap_or_default()
                    .to_string(),
                status: item
                    .get("status")
                    .and_then(|value| value.as_str())
                    .unwrap_or("idle")
                    .to_string(),
                updated_at: item
                    .get("updated_at")
                    .and_then(|value| value.as_str())
                    .unwrap_or_default()
                    .to_string(),
            })
            .collect())
    }

    pub fn messages(&self, session: &str) -> Result<Vec<HostMessage>, String> {
        let payload = self.request(
            reqwest::Method::GET,
            &format!("/sessions/{}", session),
            None,
        )?;
        let items = payload
            .get("messages")
            .and_then(|value| value.as_array())
            .cloned()
            .unwrap_or_default();
        Ok(items
            .into_iter()
            .map(|item| HostMessage {
                role: item
                    .get("role")
                    .and_then(|value| value.as_str())
                    .unwrap_or("assistant")
                    .to_string(),
                text: item
                    .get("text")
                    .and_then(|value| value.as_str())
                    .unwrap_or_default()
                    .to_string(),
            })
            .collect())
    }

    pub fn send_message(
        &self,
        session: &str,
        text: &str,
        model: Option<&str>,
    ) -> Result<(), String> {
        let mut body = serde_json::Map::new();
        body.insert(
            "text".to_string(),
            serde_json::Value::String(text.to_string()),
        );
        if let Some(model) = model {
            body.insert(
                "model".to_string(),
                serde_json::Value::String(model.to_string()),
            );
        }
        self.request(
            reqwest::Method::POST,
            &format!("/sessions/{}/messages", session),
            Some(serde_json::Value::Object(body)),
        )
        .map(|_| ())
    }

    /// Cria uma sessão no host.
    pub fn create_session(
        &self,
        title: Option<&str>,
        model: Option<&str>,
    ) -> Result<HostSession, String> {
        let mut body = serde_json::Map::new();
        if let Some(title) = title {
            body.insert("title".into(), Value::String(title.to_string()));
        }
        if let Some(model) = model {
            body.insert("model".into(), Value::String(model.to_string()));
        }
        let payload = self.request(
            reqwest::Method::POST,
            "/sessions",
            Some(Value::Object(body)),
        )?;
        Ok(HostSession {
            id: payload
                .get("id")
                .and_then(|value| value.as_str())
                .unwrap_or_default()
                .to_string(),
            title: payload
                .get("title")
                .and_then(|value| value.as_str())
                .unwrap_or("Sessão sem título")
                .to_string(),
            model: payload
                .get("model")
                .and_then(|value| value.as_str())
                .unwrap_or_default()
                .to_string(),
            status: payload
                .get("state")
                .and_then(|value| value.as_str())
                .unwrap_or("idle")
                .to_string(),
            updated_at: payload
                .get("updatedAt")
                .and_then(|value| value.as_str())
                .unwrap_or_default()
                .to_string(),
        })
    }

    /// Aprovação de tool pendente na sessão.
    pub fn pending_approval(&self, session: &str) -> Result<Option<HostApproval>, String> {
        let payload = self.request(
            reqwest::Method::GET,
            &format!("/sessions/{}", session),
            None,
        )?;
        let Some(approval) = payload.get("pendingApproval") else {
            return Ok(None);
        };
        if approval.is_null() {
            return Ok(None);
        }
        Ok(Some(HostApproval {
            id: approval
                .get("id")
                .and_then(|value| value.as_str())
                .unwrap_or_default()
                .to_string(),
            tool: approval
                .get("tool")
                .and_then(|value| value.as_str())
                .unwrap_or_default()
                .to_string(),
            arguments: approval
                .get("arguments")
                .map(|value| value.to_string())
                .unwrap_or_default(),
        }))
    }

    /// Resolve uma aprovação de tool.
    pub fn approve_tool(
        &self,
        tool: &str,
        session: Option<&str>,
        approval: Option<&str>,
        approved: bool,
    ) -> Result<(), String> {
        let mut body = serde_json::Map::new();
        if let Some(session) = session {
            body.insert("sessionId".into(), Value::String(session.to_string()));
        }
        if let Some(approval) = approval {
            body.insert("approvalId".into(), Value::String(approval.to_string()));
        }
        body.insert("approved".into(), Value::Bool(approved));
        self.request(
            reqwest::Method::POST,
            &format!("/tools/{}/approve", tool),
            Some(Value::Object(body)),
        )
        .map(|_| ())
    }

    pub fn cancel(&self, session: &str) -> Result<(), String> {
        self.request(
            reqwest::Method::POST,
            &format!("/sessions/{}/cancel", session),
            None,
        )
        .map(|_| ())
    }

    pub fn models(&self) -> Result<Vec<models::ModelInfo>, String> {
        let payload = self.request(reqwest::Method::GET, "/models", None)?;
        let items = payload
            .get("models")
            .and_then(|value| value.as_array())
            .cloned()
            .unwrap_or_default();
        Ok(items
            .into_iter()
            .filter_map(|item| serde_json::from_value::<models::ModelInfo>(item).ok())
            .collect())
    }

    /// Consome o stream SSE da sessão, chamando `on_event` para cada evento.
    ///
    /// A leitura é bloqueante: use em uma thread dedicada.
    pub fn stream_events(
        &self,
        session: &str,
        mut on_event: impl FnMut(HostEvent),
    ) -> Result<(), String> {
        let url = format!("{}/sessions/{}/events", self.base, session);
        let mut request = self.http.get(url);
        if let Some(token) = &self.token {
            request = request.header("authorization", format!("Bearer {}", token));
        }
        let response = request.send().map_err(|error| error.to_string())?;
        let status = response.status();
        if !status.is_success() {
            return Err(format!("o host recusou o stream ({}).", status));
        }

        let mut reader = BufReader::new(response);
        let mut line = String::new();
        loop {
            line.clear();
            let read = reader
                .read_line(&mut line)
                .map_err(|error| error.to_string())?;
            if read == 0 {
                break;
            }
            let trimmed = line.trim_end();
            let Some(payload) = trimmed.strip_prefix("data:") else {
                continue;
            };
            let Ok(value) = serde_json::from_str::<Value>(payload.trim()) else {
                continue;
            };
            let kind = value
                .get("type")
                .and_then(|value| value.as_str())
                .unwrap_or("")
                .to_string();
            let data = value.get("data").cloned().unwrap_or(Value::Null);
            on_event(HostEvent { kind, data });
        }
        Ok(())
    }
}

/// Descobre a origem do host local: `NOVIDIA_HOST_URL`, o arquivo de endpoint
/// gravado pelo `novidia serve` (`$NOVIDIA_HOME/host.json`) ou a porta padrão.
pub fn discover_host() -> String {
    discover_endpoint().base
}

/// Endpoint do host local (URL + credencial opcional).
#[derive(Debug, Clone)]
pub struct Endpoint {
    pub base: String,
    pub token: Option<String>,
}

/// Lê o endpoint gravado pelo host (`{ "url": ..., "token": ... }`).
pub fn discover_endpoint() -> Endpoint {
    if let Ok(url) = std::env::var("NOVIDIA_HOST_URL") {
        return Endpoint {
            base: url,
            token: std::env::var("NOVIDIA_HOST_TOKEN").ok(),
        };
    }

    if let Some(path) = endpoint_path() {
        if let Ok(raw) = std::fs::read_to_string(&path) {
            if let Ok(value) = serde_json::from_str::<Value>(&raw) {
                let base = value
                    .get("url")
                    .and_then(|value| value.as_str())
                    .map(|url| url.to_string());
                if let Some(base) = base {
                    return Endpoint {
                        base,
                        token: value
                            .get("token")
                            .and_then(|value| value.as_str())
                            .map(|token| token.to_string()),
                    };
                }
            }
        }
    }

    Endpoint {
        base: "http://127.0.0.1:8790".to_string(),
        token: std::env::var("NOVIDIA_HOST_TOKEN").ok(),
    }
}

/// Caminho do arquivo de endpoint (`$NOVIDIA_HOME/host.json`).
pub fn endpoint_path() -> Option<std::path::PathBuf> {
    if let Some(home) = std::env::var_os("NOVIDIA_HOME") {
        return Some(std::path::PathBuf::from(home).join("host.json"));
    }
    let base = std::env::var_os("XDG_STATE_HOME")
        .map(std::path::PathBuf::from)
        .or_else(|| {
            std::env::var_os("HOME").map(|home| std::path::PathBuf::from(home).join(".local/state"))
        })?;
    Some(base.join("novidia").join("host.json"))
}
