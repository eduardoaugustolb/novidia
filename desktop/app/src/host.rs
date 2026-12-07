use std::io::{BufRead, BufReader};
use std::sync::{Arc, RwLock};
use std::time::Duration;

use novidia_host::{CREDENTIAL_HEADER, HostIdentity};
use serde::Deserialize;
use serde_json::Value;

use crate::api::models;

/// Cliente do host local do harness (o processo `novidia serve` ou `--internal-host`).
#[derive(Clone)]
pub struct HostClient {
    endpoint: Arc<RwLock<Endpoint>>,
    http: reqwest::blocking::Client,
    stream_http: reqwest::blocking::Client,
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
#[derive(Debug, Clone, PartialEq)]
pub struct HostEvent {
    pub id: u64,
    pub kind: String,
    pub data: Value,
}

/// Faz o parse de uma linha `data: {...}` do stream SSE do host.
pub fn parse_sse_data_line(line: &str) -> Option<HostEvent> {
    let trimmed = line.trim_end();
    let payload = trimmed.strip_prefix("data:")?;
    let value = serde_json::from_str::<Value>(payload.trim()).ok()?;
    let id = value.get("id").and_then(Value::as_u64).unwrap_or(0);
    let kind = value
        .get("type")
        .and_then(|value| value.as_str())
        .unwrap_or("")
        .to_string();
    let data = value.get("data").cloned().unwrap_or(Value::Null);
    Some(HostEvent { id, kind, data })
}

/// Entrada de arquivo ou diretório retornada por `GET /workspace/files`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceEntry {
    pub name: String,
    pub path: String,
    pub kind: String,
    pub size: u64,
    #[serde(rename = "modified_ms")]
    pub modified_ms: u64,
}

/// Listagem de diretório retornada por `GET /workspace/files`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceListing {
    pub path: String,
    pub depth: usize,
    pub entries: Vec<WorkspaceEntry>,
}

/// Conteúdo de arquivo retornado por `GET /workspace/file`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceFile {
    pub path: String,
    pub content: String,
    pub encoding: String,
    pub truncated: bool,
    pub size: u64,
}

/// Ocorrência de busca textual retornada por `GET /workspace/search`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceMatch {
    pub path: String,
    pub line: usize,
    pub column: usize,
    pub text: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct WorkspaceSearchResponse {
    matches: Vec<WorkspaceMatch>,
}

/// Codifica um componente de query string em percent-encoding UTF-8 seguro.
pub fn encode_query_component(input: &str) -> String {
    let mut encoded = String::with_capacity(input.len());
    for byte in input.as_bytes() {
        let keep = matches!(
            *byte,
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~'
        );
        if keep {
            encoded.push(*byte as char);
        } else {
            encoded.push('%');
            encoded.push_str(&format!("{:02X}", byte));
        }
    }
    encoded
}

impl HostClient {
    pub fn new(base: impl Into<String>) -> Self {
        let mut endpoint = discover_endpoint();
        let base = base.into();
        if !base.is_empty() {
            endpoint.base = base;
        }
        Self::from_endpoint(endpoint)
    }

    pub fn from_endpoint(endpoint: Endpoint) -> Self {
        let http = reqwest::blocking::Client::builder()
            .connect_timeout(Duration::from_secs(2))
            .timeout(Duration::from_secs(10))
            .pool_max_idle_per_host(8)
            .pool_idle_timeout(Duration::from_secs(60))
            .tcp_nodelay(true)
            .build()
            .expect("falha ao criar o cliente HTTP do host");
        let stream_http = reqwest::blocking::Client::builder()
            .connect_timeout(Duration::from_secs(5))
            .tcp_nodelay(true)
            .build()
            .expect("falha ao criar o cliente SSE do host");
        Self {
            endpoint: Arc::new(RwLock::new(endpoint)),
            http,
            stream_http,
        }
    }

    pub fn endpoint(&self) -> Endpoint {
        self.endpoint
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }

    pub fn update_endpoint(&self, endpoint: Endpoint) {
        let mut guard = self
            .endpoint
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        *guard = endpoint;
    }

    pub fn base(&self) -> String {
        self.endpoint().base
    }

    fn request(
        &self,
        method: reqwest::Method,
        path: &str,
        body: Option<Value>,
    ) -> Result<Value, String> {
        let endpoint = self.endpoint();
        let url = format!("{}{}", endpoint.base.trim_end_matches('/'), path);
        let mut request = self.http.request(method, &url);
        if let Some(token) = &endpoint.token {
            request = request
                .header(CREDENTIAL_HEADER, token)
                .header("authorization", format!("Bearer {}", token));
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

    pub fn identity(&self) -> Result<HostIdentity, String> {
        let payload = self.request(reqwest::Method::GET, "/host/identity", None)?;
        serde_json::from_value(payload).map_err(|error| error.to_string())
    }

    pub fn shutdown(&self) -> Result<(), String> {
        self.request(reqwest::Method::POST, "/host/shutdown", None)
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

    /// Lista arquivos e diretórios do workspace do host (`GET /workspace/files`).
    pub fn workspace_files(
        &self,
        path: Option<&str>,
        depth: Option<usize>,
    ) -> Result<WorkspaceListing, String> {
        let mut params = Vec::new();
        if let Some(path) = path.map(str::trim).filter(|value| !value.is_empty()) {
            params.push(format!("path={}", encode_query_component(path)));
        }
        if let Some(depth) = depth {
            params.push(format!("depth={}", depth));
        }
        let endpoint = if params.is_empty() {
            "/workspace/files".to_string()
        } else {
            format!("/workspace/files?{}", params.join("&"))
        };
        let payload = self.request(reqwest::Method::GET, &endpoint, None)?;
        serde_json::from_value(payload).map_err(|error| error.to_string())
    }

    /// Lê o conteúdo textual de um arquivo do workspace (`GET /workspace/file`).
    pub fn workspace_file(&self, path: &str) -> Result<WorkspaceFile, String> {
        let endpoint = format!("/workspace/file?path={}", encode_query_component(path));
        let payload = self.request(reqwest::Method::GET, &endpoint, None)?;
        serde_json::from_value(payload).map_err(|error| error.to_string())
    }

    /// Busca ocorrências textuais nos arquivos do workspace (`GET /workspace/search`).
    pub fn workspace_search(
        &self,
        query: &str,
        path: Option<&str>,
        limit: Option<usize>,
    ) -> Result<Vec<WorkspaceMatch>, String> {
        let mut params = vec![format!("q={}", encode_query_component(query))];
        if let Some(path) = path.map(str::trim).filter(|value| !value.is_empty()) {
            params.push(format!("path={}", encode_query_component(path)));
        }
        if let Some(limit) = limit {
            params.push(format!("limit={}", limit));
        }
        let endpoint = format!("/workspace/search?{}", params.join("&"));
        let payload = self.request(reqwest::Method::GET, &endpoint, None)?;
        let response: WorkspaceSearchResponse =
            serde_json::from_value(payload).map_err(|error| error.to_string())?;
        Ok(response.matches)
    }

    /// Consome o stream SSE da sessão, chamando `on_event` para cada evento.
    ///
    /// A leitura é bloqueante: use em uma thread dedicada.
    pub fn stream_events(
        &self,
        session: &str,
        on_event: impl FnMut(HostEvent),
    ) -> Result<(), String> {
        self.stream_events_after(session, None, on_event)
    }

    /// Consome o stream SSE da sessão a partir de `after_id` (`Last-Event-ID`).
    ///
    /// Usa um cliente dedicado sem timeout total de resposta para suportar
    /// gerações e sessões longas sem queda a cada 10s.
    pub fn stream_events_after(
        &self,
        session: &str,
        after_id: Option<u64>,
        mut on_event: impl FnMut(HostEvent),
    ) -> Result<(), String> {
        let endpoint = self.endpoint();
        let base = endpoint.base.trim_end_matches('/');
        let url = match after_id {
            Some(cursor) => format!(
                "{}/sessions/{}/events?lastEventId={}",
                base, session, cursor
            ),
            None => format!("{}/sessions/{}/events", base, session),
        };
        let mut request = self.stream_http.get(url);
        if let Some(token) = &endpoint.token {
            request = request
                .header(CREDENTIAL_HEADER, token)
                .header("authorization", format!("Bearer {}", token));
        }
        if let Some(cursor) = after_id {
            request = request.header("last-event-id", cursor.to_string());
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
            if let Some(event) = parse_sse_data_line(&line) {
                on_event(event);
            }
        }
        Ok(())
    }
}

/// Descobre a origem do host local: `NOVIDIA_HOST_URL`, o arquivo de endpoint
/// gravado pelo `novidia serve` (`$NOVIDIA_HOME/host.json`) ou a porta padrão.
pub fn discover_host() -> String {
    discover_endpoint().base
}

/// Endpoint do host local (URL + credencial opcional + metadados).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Endpoint {
    pub base: String,
    pub token: Option<String>,
    pub pid: Option<u32>,
    pub instance_id: Option<String>,
}

/// Lê o endpoint gravado pelo host (`{ "url": ..., "token": ... }`).
pub fn discover_endpoint() -> Endpoint {
    if let Ok(url) = std::env::var("NOVIDIA_HOST_URL") {
        return Endpoint {
            base: url,
            token: std::env::var("NOVIDIA_HOST_TOKEN").ok(),
            pid: None,
            instance_id: None,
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
                        pid: value
                            .get("pid")
                            .and_then(|value| value.as_u64())
                            .map(|pid| pid as u32),
                        instance_id: value
                            .get("instanceId")
                            .and_then(|value| value.as_str())
                            .map(|id| id.to_string()),
                    };
                }
            }
        }
    }

    Endpoint {
        base: "http://127.0.0.1:8790".to_string(),
        token: std::env::var("NOVIDIA_HOST_TOKEN").ok(),
        pid: None,
        instance_id: None,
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encode_query_component_escapes_reserved_and_utf8_bytes() {
        assert_eq!(encode_query_component("src/main.rs"), "src%2Fmain.rs");
        assert_eq!(encode_query_component("a b&c=1"), "a%20b%26c%3D1");
        assert_eq!(encode_query_component("ação"), "a%C3%A7%C3%A3o");
    }

    #[test]
    fn workspace_dtos_deserialize_host_contract() {
        let listing_json = r#"{
            "path": ".",
            "depth": 1,
            "entries": [
                {"name": "src", "path": "src", "kind": "dir", "size": 0, "modified_ms": 1700000},
                {"name": "Cargo.toml", "path": "Cargo.toml", "kind": "file", "size": 512, "modified_ms": 1700001}
            ]
        }"#;
        let listing: WorkspaceListing =
            serde_json::from_str(listing_json).expect("desserializa WorkspaceListing");
        assert_eq!(listing.entries.len(), 2);
        assert_eq!(listing.entries[0].kind, "dir");
        assert_eq!(listing.entries[1].size, 512);
        assert_eq!(listing.entries[1].modified_ms, 1700001);

        let file_json = r#"{
            "path": "README.md",
            "content": "Olá",
            "encoding": "utf8",
            "truncated": false,
            "size": 4
        }"#;
        let file: WorkspaceFile =
            serde_json::from_str(file_json).expect("desserializa WorkspaceFile");
        assert_eq!(file.path, "README.md");
        assert!(!file.truncated);

        let search_json = r#"{
            "matches": [
                {"path": "src/main.rs", "line": 12, "column": 5, "text": "fn main() {}"}
            ]
        }"#;
        let search: WorkspaceSearchResponse =
            serde_json::from_str(search_json).expect("desserializa WorkspaceSearchResponse");
        assert_eq!(search.matches.len(), 1);
        assert_eq!(search.matches[0].line, 12);
    }

    #[test]
    fn parse_sse_data_line_extracts_id_kind_and_data() {
        let line =
            r#"data: {"id":42,"sessionId":"s1","type":"assistant.delta","data":{"text":"olá"}}"#;
        let event = parse_sse_data_line(line).expect("evento válido");
        assert_eq!(event.id, 42);
        assert_eq!(event.kind, "assistant.delta");
        assert_eq!(event.data["text"], "olá");

        assert!(parse_sse_data_line("event: assistant.delta").is_none());
        assert!(parse_sse_data_line("data: not-json").is_none());
    }
}
