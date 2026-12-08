//! Server configuration: the config file format and the resolved transport
//! configuration.
//!
//! The file format matches the reference harness and the common MCP client
//! conventions: a `mcpServers` (or `mcp_servers`) mapping of server name to
//! an entry that names either a command (stdio) or a URL (HTTP or SSE).
//!
//! ```json
//! {
//!   "mcpServers": {
//!     "docs": { "type": "stdio", "command": "docs-server", "args": ["--port", "0"] },
//!     "search": { "type": "http", "url": "https://mcp.example.com/mcp", "headers": { "X-Key": "…" } }
//!   }
//! }
//! ```

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::error::{McpError, McpResult};
use crate::transport::{
    HttpConfig, HttpTransport, HttpTransportMode, McpTransport, StdioConfig, StdioFraming,
    StdioTransport,
};
use crate::yaml;

/// How a server is reached.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ServerConfig {
    /// A child process spoken to over stdin and stdout.
    Stdio(StdioConfig),
    /// A server reachable over HTTP (Streamable HTTP or legacy HTTP+SSE).
    Http(HttpConfig),
}

impl ServerConfig {
    /// Build the transport described by the configuration.
    pub fn build_transport(&self) -> McpResult<Arc<dyn McpTransport>> {
        match self {
            ServerConfig::Stdio(config) => {
                Ok(Arc::new(StdioTransport::new(config.clone())) as Arc<dyn McpTransport>)
            }
            ServerConfig::Http(config) => {
                Ok(Arc::new(HttpTransport::new(config.clone())?) as Arc<dyn McpTransport>)
            }
        }
    }

    /// Whether the server is reached over the network.
    pub fn is_remote(&self) -> bool {
        matches!(self, ServerConfig::Http(_))
    }
}

/// One configured server, before the defaults are resolved.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ServerEntry {
    /// Transport name: `stdio`, `http` or `sse`.
    #[serde(rename = "type", default, skip_serializing_if = "Option::is_none")]
    pub transport_type: Option<String>,
    /// Alternative transport name used by the reference harness:
    /// `stdio` or `streamable-http`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transport: Option<String>,
    /// Executable of a stdio server.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
    /// Arguments of a stdio server.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub args: Vec<String>,
    /// Environment variables of a stdio server.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub env: BTreeMap<String, String>,
    /// Working directory of a stdio server.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
    /// Endpoint of an HTTP or SSE server.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    /// Extra headers of an HTTP or SSE server.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub headers: BTreeMap<String, String>,
    /// Framing of a stdio server: `lines` or `content-length`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub framing: Option<String>,
    /// Deadline of one request, in milliseconds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timeout_ms: Option<u64>,
    /// Whether the server should be started.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enabled: Option<bool>,
}

impl ServerEntry {
    /// Read one entry from its JSON representation.
    pub fn from_value(value: &Value) -> McpResult<Self> {
        let object = value
            .as_object()
            .ok_or_else(|| McpError::Config("a MCP server entry is not an object".to_string()))?;
        let mut entry = ServerEntry::default();
        for (key, item) in object {
            match key.as_str() {
                "type" | "transportType" => {
                    entry.transport_type = Some(as_string(item, "type")?);
                }
                "transport" => {
                    entry.transport = Some(as_string(item, "transport")?);
                }
                "command" => {
                    entry.command = Some(as_string(item, "command")?);
                }
                "args" => {
                    entry.args = match item {
                        Value::Array(items) => items
                            .iter()
                            .map(|item| as_string(item, "args"))
                            .collect::<McpResult<Vec<String>>>()?,
                        _ => {
                            return Err(McpError::Config(
                                "the `args` field of a MCP server entry is not a list".to_string(),
                            ));
                        }
                    };
                }
                "env" => {
                    entry.env = as_string_map(item, "env")?;
                }
                "cwd" => {
                    entry.cwd = Some(as_string(item, "cwd")?);
                }
                "url" => {
                    entry.url = Some(as_string(item, "url")?);
                }
                "headers" => {
                    entry.headers = as_string_map(item, "headers")?;
                }
                "framing" => {
                    entry.framing = Some(as_string(item, "framing")?);
                }
                "timeout_ms" | "timeoutMs" | "tool_timeout_ms" => {
                    entry.timeout_ms = Some(as_u64(item, "timeout_ms")?);
                }
                "enabled" => {
                    entry.enabled = Some(as_bool(item, "enabled")?);
                }
                other => {
                    return Err(McpError::Config(format!(
                        "unknown field `{other}` in a MCP server entry"
                    )));
                }
            }
        }
        Ok(entry)
    }

    /// Whether the entry asks for a running server.
    pub fn is_enabled(&self) -> bool {
        self.enabled.unwrap_or(true)
    }

    /// Resolve the entry into a transport configuration.
    pub fn resolve(&self) -> McpResult<ServerConfig> {
        let kind = self.transport_kind();
        match kind {
            TransportKind::Stdio => {
                let command = self
                    .command
                    .clone()
                    .filter(|command| !command.trim().is_empty())
                    .ok_or_else(|| {
                        McpError::Config("a stdio MCP server entry needs a `command`".to_string())
                    })?;
                let framing = match &self.framing {
                    Some(framing) => StdioFraming::parse(framing)?,
                    None => StdioFraming::default(),
                };
                Ok(ServerConfig::Stdio(StdioConfig {
                    command,
                    args: self.args.clone(),
                    env: self.env.clone(),
                    cwd: self.cwd.clone().map(PathBuf::from),
                    framing,
                }))
            }
            TransportKind::Http(mode) => {
                let url = self
                    .url
                    .clone()
                    .filter(|url| !url.trim().is_empty())
                    .ok_or_else(|| {
                        McpError::Config("an HTTP MCP server entry needs a `url`".to_string())
                    })?;
                Ok(ServerConfig::Http(HttpConfig {
                    url,
                    headers: self.headers.clone(),
                    mode,
                }))
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TransportKind {
    Stdio,
    Http(HttpTransportMode),
}

/// The MCP servers declared by one configuration file.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct McpConfigFile {
    /// The configured servers, keyed by their name.
    #[serde(default)]
    pub servers: BTreeMap<String, ServerEntry>,
}

impl McpConfigFile {
    /// Read the server map from an already parsed document.
    pub fn from_value(value: &Value) -> McpResult<Self> {
        let object = value.as_object().ok_or_else(|| {
            McpError::Config("a MCP configuration file must hold an object".to_string())
        })?;
        let section = ["mcpServers", "mcp_servers", "servers"]
            .iter()
            .find_map(|name| object.get(*name));
        let Some(section) = section else {
            return Ok(McpConfigFile::default());
        };
        let section = section.as_object().ok_or_else(|| {
            McpError::Config("the `mcpServers` section must hold an object".to_string())
        })?;
        let mut servers = BTreeMap::new();
        for (name, entry) in section {
            servers.insert(name.clone(), ServerEntry::from_value(entry)?);
        }
        Ok(McpConfigFile { servers })
    }

    /// Read a JSON configuration file.
    pub fn from_json(text: &str) -> McpResult<Self> {
        let value: Value = serde_json::from_str(text)
            .map_err(|error| McpError::Config(format!("invalid JSON configuration: {error}")))?;
        McpConfigFile::from_value(&value)
    }

    /// Read a YAML configuration file.
    pub fn from_yaml(text: &str) -> McpResult<Self> {
        let value = yaml::parse_yaml(text)?;
        McpConfigFile::from_value(&value)
    }

    /// Read a configuration file, accepting JSON and YAML.
    pub fn from_text(text: &str) -> McpResult<Self> {
        match serde_json::from_str::<Value>(text) {
            Ok(value) => McpConfigFile::from_value(&value),
            Err(json_error) => match yaml::parse_yaml(text) {
                Ok(value) => McpConfigFile::from_value(&value),
                Err(yaml_error) => Err(McpError::Config(format!(
                    "the MCP configuration is neither valid JSON ({json_error}) nor valid YAML ({yaml_error})"
                ))),
            },
        }
    }

    /// Read a configuration file from disk.
    pub fn from_path(path: &Path) -> McpResult<Self> {
        let text = std::fs::read_to_string(path).map_err(|error| {
            McpError::Config(format!(
                "could not read the MCP configuration `{}`: {error}",
                path.display()
            ))
        })?;
        McpConfigFile::from_text(&text)
    }

    /// The resolved transport configurations, keyed by server name.
    pub fn resolve(&self) -> McpResult<BTreeMap<String, ServerConfig>> {
        let mut resolved = BTreeMap::new();
        for (name, entry) in &self.servers {
            if !entry.is_enabled() {
                continue;
            }
            resolved.insert(name.clone(), entry.resolve()?);
        }
        Ok(resolved)
    }
}

impl std::str::FromStr for McpConfigFile {
    type Err = McpError;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        McpConfigFile::from_text(text)
    }
}

impl ServerEntry {
    fn transport_kind(&self) -> TransportKind {
        let name = self
            .transport_type
            .as_deref()
            .or(self.transport.as_deref())
            .map(|value| value.trim().to_ascii_lowercase());
        match name.as_deref() {
            Some("stdio") => TransportKind::Stdio,
            Some("http") | Some("streamable-http") | Some("streamable_http") => {
                TransportKind::Http(HttpTransportMode::Streamable)
            }
            Some("sse") | Some("http-sse") => TransportKind::Http(HttpTransportMode::Sse),
            _ => {
                if self
                    .command
                    .as_deref()
                    .is_some_and(|value| !value.trim().is_empty())
                {
                    TransportKind::Stdio
                } else {
                    TransportKind::Http(HttpTransportMode::Streamable)
                }
            }
        }
    }
}

fn as_string(value: &Value, field: &str) -> McpResult<String> {
    match value {
        Value::String(text) => Ok(text.clone()),
        Value::Number(number) => Ok(number.to_string()),
        Value::Bool(flag) => Ok(flag.to_string()),
        Value::Null => Ok(String::new()),
        _ => Err(McpError::Config(format!(
            "the `{field}` field must be a string"
        ))),
    }
}

fn as_u64(value: &Value, field: &str) -> McpResult<u64> {
    value
        .as_u64()
        .ok_or_else(|| McpError::Config(format!("the `{field}` field must be a number")))
}

fn as_bool(value: &Value, field: &str) -> McpResult<bool> {
    value
        .as_bool()
        .ok_or_else(|| McpError::Config(format!("the `{field}` field must be a boolean")))
}

fn as_string_map(value: &Value, field: &str) -> McpResult<BTreeMap<String, String>> {
    let object = value
        .as_object()
        .ok_or_else(|| McpError::Config(format!("the `{field}` field must be an object")))?;
    let mut map = BTreeMap::new();
    for (name, item) in object {
        map.insert(name.clone(), as_string(item, field)?);
    }
    Ok(map)
}
