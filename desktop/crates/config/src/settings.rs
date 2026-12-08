//! Layered, schema-validated configuration.
//!
//! The original harness derives its settings forms from the schema of every
//! mounted plugin. This port keeps that shape — a declared field schema, a
//! resolved value built by merging layers, and path-addressed edits that never
//! erase a field the caller never saw — but resolves the fields eagerly so
//! the desktop app gets a strongly typed model instead of unconstrained JSON.
//!
//! Layers are applied in this order, each one overriding the previous:
//!
//! ```text
//! defaults → global → home → profile → session
//! ```
//!
//! Every durable layer is one YAML (or JSON) document holding only the fields
//! that layer overrides. Writes are atomic and validated against the resolved
//! configuration before they reach the disk.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::error::{ConfigError, Result};
use crate::fs;

/// The scope of one settings layer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SettingsScope {
    /// Deployment-wide defaults shared by every profile.
    Global,
    /// Per-user defaults stored in the harness home.
    Home,
    /// Per-profile overrides.
    Profile,
    /// Per-session overrides; never shared with other sessions.
    Session,
}

impl SettingsScope {
    /// Every scope, from the broadest to the narrowest.
    pub const ALL: [SettingsScope; 4] = [
        SettingsScope::Global,
        SettingsScope::Home,
        SettingsScope::Profile,
        SettingsScope::Session,
    ];

    /// Human label used in diagnostics.
    pub fn label(self) -> &'static str {
        match self {
            SettingsScope::Global => "global",
            SettingsScope::Home => "home",
            SettingsScope::Profile => "profile",
            SettingsScope::Session => "session",
        }
    }
}

/// The kind of value one field accepts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum FieldKind {
    /// A single string.
    String,
    /// A whole number.
    Integer,
    /// A fractional number.
    Float,
    /// A flag.
    Boolean,
    /// An ordered list of names.
    StringList,
    /// A list of MCP server declarations.
    ServerList,
}

/// The configuration fields the desktop harness understands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SettingsField {
    /// Registered provider route.
    Provider,
    /// Provider-owned model id.
    Model,
    /// Reasoning effort requested from the provider.
    ReasoningEffort,
    /// Endpoint base URL.
    BaseUrl,
    /// Sampling temperature.
    Temperature,
    /// Per-request output cap.
    MaxTokens,
    /// Context capacity assumed when the model declares none.
    DefaultContextWindow,
    /// Enabled tool names.
    Tools,
    /// Enabled MCP servers.
    McpServers,
    /// Enabled skills.
    Skills,
    /// Sandbox execution mode.
    Sandbox,
    /// Whether product telemetry is reported.
    Telemetry,
}

impl SettingsField {
    /// Every declared field.
    pub const ALL: [SettingsField; 12] = [
        SettingsField::Provider,
        SettingsField::Model,
        SettingsField::ReasoningEffort,
        SettingsField::BaseUrl,
        SettingsField::Temperature,
        SettingsField::MaxTokens,
        SettingsField::DefaultContextWindow,
        SettingsField::Tools,
        SettingsField::McpServers,
        SettingsField::Skills,
        SettingsField::Sandbox,
        SettingsField::Telemetry,
    ];

    /// The field name used in documents and on the wire.
    pub fn as_str(self) -> &'static str {
        match self {
            SettingsField::Provider => "provider",
            SettingsField::Model => "model",
            SettingsField::ReasoningEffort => "reasoningEffort",
            SettingsField::BaseUrl => "baseUrl",
            SettingsField::Temperature => "temperature",
            SettingsField::MaxTokens => "maxTokens",
            SettingsField::DefaultContextWindow => "defaultContextWindow",
            SettingsField::Tools => "tools",
            SettingsField::McpServers => "mcpServers",
            SettingsField::Skills => "skills",
            SettingsField::Sandbox => "sandbox",
            SettingsField::Telemetry => "telemetry",
        }
    }

    /// Parses a field name.
    pub fn parse(name: &str) -> Result<Self> {
        SettingsField::ALL
            .into_iter()
            .find(|field| field.as_str() == name)
            .ok_or_else(|| ConfigError::UnknownField {
                field: name.to_string(),
            })
    }

    /// The kind of value the field accepts.
    pub fn kind(self) -> FieldKind {
        match self {
            SettingsField::Provider
            | SettingsField::Model
            | SettingsField::ReasoningEffort
            | SettingsField::BaseUrl => FieldKind::String,
            SettingsField::Temperature => FieldKind::Float,
            SettingsField::MaxTokens | SettingsField::DefaultContextWindow => FieldKind::Integer,
            SettingsField::Tools | SettingsField::Skills => FieldKind::StringList,
            SettingsField::McpServers => FieldKind::ServerList,
            SettingsField::Sandbox => FieldKind::String,
            SettingsField::Telemetry => FieldKind::Boolean,
        }
    }

    /// The built-in default of the field, when it has one.
    pub fn default_value(self) -> Option<SettingsValue> {
        match self {
            SettingsField::Provider => Some(SettingsValue::String(default_settings().provider)),
            SettingsField::Model => Some(SettingsValue::String(default_settings().model)),
            SettingsField::ReasoningEffort => default_settings()
                .reasoning_effort
                .map(SettingsValue::String),
            SettingsField::BaseUrl => Some(SettingsValue::String(
                default_settings().base_url.unwrap_or_default(),
            )),
            SettingsField::Temperature => Some(SettingsValue::Float(f64::from(
                default_settings().temperature,
            ))),
            SettingsField::MaxTokens => Some(SettingsValue::Integer(i64::from(
                default_settings().max_tokens,
            ))),
            SettingsField::DefaultContextWindow => Some(SettingsValue::Integer(i64::from(
                default_settings().default_context_window,
            ))),
            SettingsField::Tools => Some(SettingsValue::StringList(Vec::new())),
            SettingsField::McpServers => Some(SettingsValue::Servers(Vec::new())),
            SettingsField::Skills => Some(SettingsValue::StringList(Vec::new())),
            SettingsField::Sandbox => Some(SettingsValue::String(
                default_settings().sandbox.as_str().to_string(),
            )),
            SettingsField::Telemetry => Some(SettingsValue::Bool(default_settings().telemetry)),
        }
    }
}

/// One MCP server declaration.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct McpServerConfig {
    /// Unique server name.
    pub name: String,
    /// Command launching the server.
    pub command: String,
    /// Arguments passed to the command.
    #[serde(default)]
    pub args: Vec<String>,
    /// Whether the server starts with the session.
    #[serde(default = "default_true")]
    pub enabled: bool,
}

fn default_true() -> bool {
    true
}

/// The sandbox execution mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum SandboxMode {
    /// The agent may read but not write.
    ReadOnly,
    /// The agent may write inside the workspace.
    WorkspaceWrite,
    /// The agent is unconfined.
    DangerFullAccess,
}

impl SandboxMode {
    /// The wire name of the mode.
    pub fn as_str(self) -> &'static str {
        match self {
            SandboxMode::ReadOnly => "read-only",
            SandboxMode::WorkspaceWrite => "workspace-write",
            SandboxMode::DangerFullAccess => "danger-full-access",
        }
    }

    /// Parses a wire name.
    pub fn parse(value: &str) -> Result<Self> {
        match value {
            "read-only" => Ok(SandboxMode::ReadOnly),
            "workspace-write" => Ok(SandboxMode::WorkspaceWrite),
            "danger-full-access" => Ok(SandboxMode::DangerFullAccess),
            other => Err(ConfigError::validation(
                SettingsField::Sandbox.as_str(),
                format!("\"{other}\" is not a sandbox mode"),
            )),
        }
    }
}

/// A value of one settings field.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum SettingsValue {
    /// A flag.
    Bool(bool),
    /// A whole number.
    Integer(i64),
    /// A fractional number.
    Float(f64),
    /// A single string.
    String(String),
    /// An ordered list of names.
    StringList(Vec<String>),
    /// A list of MCP server declarations.
    Servers(Vec<McpServerConfig>),
}

impl SettingsValue {
    /// Parses a textual value for one field, the way a CLI would.
    pub fn parse(field: SettingsField, text: &str) -> Result<Self> {
        let trimmed = text.trim();
        match field.kind() {
            FieldKind::String => Ok(SettingsValue::String(trimmed.to_string())),
            FieldKind::Boolean => match trimmed.to_ascii_lowercase().as_str() {
                "true" | "1" | "yes" | "on" => Ok(SettingsValue::Bool(true)),
                "false" | "0" | "no" | "off" => Ok(SettingsValue::Bool(false)),
                other => Err(ConfigError::validation(
                    field.as_str(),
                    format!("\"{other}\" is not a boolean"),
                )),
            },
            FieldKind::Integer => {
                trimmed
                    .parse::<i64>()
                    .map(SettingsValue::Integer)
                    .map_err(|_| {
                        ConfigError::validation(
                            field.as_str(),
                            format!("\"{trimmed}\" is not an integer"),
                        )
                    })
            }
            FieldKind::Float => trimmed
                .parse::<f64>()
                .map(SettingsValue::Float)
                .map_err(|_| {
                    ConfigError::validation(
                        field.as_str(),
                        format!("\"{trimmed}\" is not a number"),
                    )
                }),
            FieldKind::StringList => Ok(SettingsValue::StringList(
                trimmed
                    .split(',')
                    .map(str::trim)
                    .filter(|item| !item.is_empty())
                    .map(str::to_string)
                    .collect(),
            )),
            FieldKind::ServerList => Err(ConfigError::validation(
                field.as_str(),
                "MCP servers are configured as objects, not as text",
            )),
        }
    }

    /// The string form of the value, when it has one.
    pub fn as_str(&self) -> Option<&str> {
        match self {
            SettingsValue::String(value) => Some(value),
            _ => None,
        }
    }

    /// The numeric form of the value, when it has one.
    pub fn as_f64(&self) -> Option<f64> {
        match self {
            SettingsValue::Integer(value) => Some(*value as f64),
            SettingsValue::Float(value) => Some(*value),
            _ => None,
        }
    }

    /// The boolean form of the value, when it has one.
    pub fn as_bool(&self) -> Option<bool> {
        match self {
            SettingsValue::Bool(value) => Some(*value),
            _ => None,
        }
    }

    /// The list form of the value, when it has one.
    pub fn as_string_list(&self) -> Option<&[String]> {
        match self {
            SettingsValue::StringList(values) => Some(values),
            _ => None,
        }
    }
}

/// One field of the declared schema.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FieldSchema {
    /// The field.
    pub field: SettingsField,
    /// The accepted value kind.
    pub kind: FieldKind,
    /// Whether the field must resolve to a value.
    pub required: bool,
    /// The built-in default, when the field has one.
    pub default: Option<SettingsValue>,
    /// What the field controls.
    pub description: String,
}

/// The resolved configuration: every field has a concrete value.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Settings {
    /// Registered provider route.
    pub provider: String,
    /// Provider-owned model id.
    pub model: String,
    /// Reasoning effort requested from the provider.
    pub reasoning_effort: Option<String>,
    /// Endpoint base URL.
    pub base_url: Option<String>,
    /// Sampling temperature.
    pub temperature: f32,
    /// Per-request output cap.
    pub max_tokens: u32,
    /// Context capacity assumed when the model declares none.
    pub default_context_window: u32,
    /// Enabled tool names.
    pub tools: Vec<String>,
    /// Enabled MCP servers.
    pub mcp_servers: Vec<McpServerConfig>,
    /// Enabled skills.
    pub skills: Vec<String>,
    /// Sandbox execution mode.
    pub sandbox: SandboxMode,
    /// Whether product telemetry is reported.
    pub telemetry: bool,
}

/// The built-in defaults, the first layer of every resolution.
pub fn default_settings() -> Settings {
    Settings {
        provider: "deepseek".to_string(),
        model: "deepseek-v4-pro".to_string(),
        reasoning_effort: None,
        base_url: Some("https://api.deepseek.com/anthropic".to_string()),
        temperature: 0.0,
        max_tokens: 256_000,
        default_context_window: 1_000_000,
        tools: Vec::new(),
        mcp_servers: Vec::new(),
        skills: Vec::new(),
        sandbox: SandboxMode::WorkspaceWrite,
        telemetry: false,
    }
}

/// The declared schema of every field.
pub fn schema() -> Vec<FieldSchema> {
    SettingsField::ALL
        .into_iter()
        .map(|field| FieldSchema {
            field,
            kind: field.kind(),
            required: matches!(field, SettingsField::Provider | SettingsField::Model),
            default: field.default_value(),
            description: match field {
                SettingsField::Provider => "Registered provider route.".to_string(),
                SettingsField::Model => "Provider-owned model id.".to_string(),
                SettingsField::ReasoningEffort => {
                    "Reasoning effort: off, low, high or max.".to_string()
                }
                SettingsField::BaseUrl => "Endpoint base URL.".to_string(),
                SettingsField::Temperature => "Sampling temperature between 0 and 2.".to_string(),
                SettingsField::MaxTokens => "Per-request output cap.".to_string(),
                SettingsField::DefaultContextWindow => {
                    "Context capacity assumed when the model declares none.".to_string()
                }
                SettingsField::Tools => "Enabled tool names.".to_string(),
                SettingsField::McpServers => "Enabled MCP servers.".to_string(),
                SettingsField::Skills => "Enabled skills.".to_string(),
                SettingsField::Sandbox => {
                    "Sandbox mode: read-only, workspace-write or danger-full-access.".to_string()
                }
                SettingsField::Telemetry => "Whether product telemetry is reported.".to_string(),
            },
        })
        .collect()
}

/// One layer: only the fields this layer overrides.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct SettingsLayer {
    /// Registered provider route.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider: Option<String>,
    /// Provider-owned model id.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// Reasoning effort requested from the provider.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning_effort: Option<String>,
    /// Endpoint base URL.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_url: Option<String>,
    /// Sampling temperature.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub temperature: Option<f32>,
    /// Per-request output cap.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_tokens: Option<u32>,
    /// Context capacity assumed when the model declares none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_context_window: Option<u32>,
    /// Enabled tool names.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tools: Option<Vec<String>>,
    /// Enabled MCP servers.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mcp_servers: Option<Vec<McpServerConfig>>,
    /// Enabled skills.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skills: Option<Vec<String>>,
    /// Sandbox execution mode.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sandbox: Option<SandboxMode>,
    /// Whether product telemetry is reported.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub telemetry: Option<bool>,
}

impl SettingsLayer {
    /// An empty layer.
    pub fn empty() -> Self {
        Self::default()
    }

    /// The value this layer holds for one field.
    pub fn get(&self, field: SettingsField) -> Option<SettingsValue> {
        match field {
            SettingsField::Provider => self.provider.clone().map(SettingsValue::String),
            SettingsField::Model => self.model.clone().map(SettingsValue::String),
            SettingsField::ReasoningEffort => {
                self.reasoning_effort.clone().map(SettingsValue::String)
            }
            SettingsField::BaseUrl => self.base_url.clone().map(SettingsValue::String),
            SettingsField::Temperature => self
                .temperature
                .map(|value| SettingsValue::Float(f64::from(value))),
            SettingsField::MaxTokens => self
                .max_tokens
                .map(|value| SettingsValue::Integer(i64::from(value))),
            SettingsField::DefaultContextWindow => self
                .default_context_window
                .map(|value| SettingsValue::Integer(i64::from(value))),
            SettingsField::Tools => self.tools.clone().map(SettingsValue::StringList),
            SettingsField::McpServers => self.mcp_servers.clone().map(SettingsValue::Servers),
            SettingsField::Skills => self.skills.clone().map(SettingsValue::StringList),
            SettingsField::Sandbox => self
                .sandbox
                .map(|mode| SettingsValue::String(mode.as_str().to_string())),
            SettingsField::Telemetry => self.telemetry.map(SettingsValue::Bool),
        }
    }

    /// Stores one value in this layer, validating it against the field schema.
    pub fn set(&mut self, field: SettingsField, value: SettingsValue) -> Result<()> {
        match (field, value) {
            (SettingsField::Provider, SettingsValue::String(value)) => {
                self.provider = Some(value);
            }
            (SettingsField::Model, SettingsValue::String(value)) => {
                self.model = Some(value);
            }
            (SettingsField::ReasoningEffort, SettingsValue::String(value)) => {
                self.reasoning_effort = Some(value);
            }
            (SettingsField::BaseUrl, SettingsValue::String(value)) => {
                self.base_url = Some(value);
            }
            (SettingsField::Temperature, SettingsValue::Float(value)) => {
                self.temperature = Some(value as f32);
            }
            (SettingsField::MaxTokens, SettingsValue::Integer(value)) => {
                let converted = u32::try_from(value).map_err(|_| {
                    ConfigError::validation(
                        SettingsField::MaxTokens.as_str(),
                        format!("{value} is not a positive output cap"),
                    )
                })?;
                self.max_tokens = Some(converted);
            }
            (SettingsField::DefaultContextWindow, SettingsValue::Integer(value)) => {
                let converted = u32::try_from(value).map_err(|_| {
                    ConfigError::validation(
                        SettingsField::DefaultContextWindow.as_str(),
                        format!("{value} is not a positive context window"),
                    )
                })?;
                self.default_context_window = Some(converted);
            }
            (SettingsField::Tools, SettingsValue::StringList(value)) => {
                self.tools = Some(value);
            }
            (SettingsField::McpServers, SettingsValue::Servers(value)) => {
                self.mcp_servers = Some(value);
            }
            (SettingsField::Skills, SettingsValue::StringList(value)) => {
                self.skills = Some(value);
            }
            (SettingsField::Sandbox, SettingsValue::String(value)) => {
                self.sandbox = Some(SandboxMode::parse(&value)?);
            }
            (SettingsField::Telemetry, SettingsValue::Bool(value)) => {
                self.telemetry = Some(value);
            }
            (field, value) => {
                return Err(ConfigError::validation(
                    field.as_str(),
                    format!("value {value:?} does not fit the field kind"),
                ));
            }
        }
        self.validate_field(field)
    }

    /// Removes one field from this layer.
    pub fn unset(&mut self, field: SettingsField) {
        match field {
            SettingsField::Provider => self.provider = None,
            SettingsField::Model => self.model = None,
            SettingsField::ReasoningEffort => self.reasoning_effort = None,
            SettingsField::BaseUrl => self.base_url = None,
            SettingsField::Temperature => self.temperature = None,
            SettingsField::MaxTokens => self.max_tokens = None,
            SettingsField::DefaultContextWindow => self.default_context_window = None,
            SettingsField::Tools => self.tools = None,
            SettingsField::McpServers => self.mcp_servers = None,
            SettingsField::Skills => self.skills = None,
            SettingsField::Sandbox => self.sandbox = None,
            SettingsField::Telemetry => self.telemetry = None,
        }
    }

    /// Whether the layer holds no field.
    pub fn is_empty(&self) -> bool {
        self.get(SettingsField::Provider).is_none()
            && self.get(SettingsField::Model).is_none()
            && self.get(SettingsField::ReasoningEffort).is_none()
            && self.get(SettingsField::BaseUrl).is_none()
            && self.get(SettingsField::Temperature).is_none()
            && self.get(SettingsField::MaxTokens).is_none()
            && self.get(SettingsField::DefaultContextWindow).is_none()
            && self.get(SettingsField::Tools).is_none()
            && self.get(SettingsField::McpServers).is_none()
            && self.get(SettingsField::Skills).is_none()
            && self.get(SettingsField::Sandbox).is_none()
            && self.get(SettingsField::Telemetry).is_none()
    }

    /// Validates every field this layer holds.
    pub fn validate(&self) -> Result<()> {
        for field in SettingsField::ALL {
            self.validate_field(field)?;
        }
        Ok(())
    }

    /// Validates one field this layer holds.
    pub fn validate_field(&self, field: SettingsField) -> Result<()> {
        let name = field.as_str();
        match field {
            SettingsField::Provider => {
                if let Some(value) = &self.provider {
                    require_non_empty(name, value, 128)?;
                }
            }
            SettingsField::Model => {
                if let Some(value) = &self.model {
                    require_non_empty(name, value, 256)?;
                }
            }
            SettingsField::ReasoningEffort => {
                if let Some(value) = &self.reasoning_effort {
                    if !matches!(value.as_str(), "off" | "low" | "high" | "max") {
                        return Err(ConfigError::validation(
                            name,
                            format!("\"{value}\" is not one of off, low, high, max"),
                        ));
                    }
                }
            }
            SettingsField::BaseUrl => {
                if let Some(value) = &self.base_url {
                    validate_base_url(name, value)?;
                }
            }
            SettingsField::Temperature => {
                if let Some(value) = self.temperature {
                    if !(0.0..=2.0).contains(&value) {
                        return Err(ConfigError::validation(
                            name,
                            format!("temperature {value} is outside 0..=2"),
                        ));
                    }
                }
            }
            SettingsField::MaxTokens => {
                if let Some(value) = self.max_tokens {
                    if value == 0 {
                        return Err(ConfigError::validation(
                            name,
                            "maxTokens must be a positive integer",
                        ));
                    }
                }
            }
            SettingsField::DefaultContextWindow => {
                if let Some(value) = self.default_context_window {
                    if value == 0 {
                        return Err(ConfigError::validation(
                            name,
                            "defaultContextWindow must be a positive integer",
                        ));
                    }
                }
            }
            SettingsField::Tools => {
                if let Some(values) = &self.tools {
                    validate_name_list(name, values)?;
                }
            }
            SettingsField::Skills => {
                if let Some(values) = &self.skills {
                    validate_name_list(name, values)?;
                }
            }
            SettingsField::McpServers => {
                if let Some(servers) = &self.mcp_servers {
                    let mut seen = BTreeSet::new();
                    for server in servers {
                        require_non_empty(name, &server.name, 128)?;
                        require_non_empty(name, &server.command, 512)?;
                        if !seen.insert(server.name.clone()) {
                            return Err(ConfigError::validation(
                                name,
                                format!("MCP server \"{}\" is declared twice", server.name),
                            ));
                        }
                    }
                }
            }
            SettingsField::Sandbox => {}
            SettingsField::Telemetry => {}
        }
        Ok(())
    }

    /// Merges another layer over this one; the other layer wins per field.
    pub fn merged_with(&self, over: &SettingsLayer) -> SettingsLayer {
        let mut merged = self.clone();
        if over.provider.is_some() {
            merged.provider = over.provider.clone();
        }
        if over.model.is_some() {
            merged.model = over.model.clone();
        }
        if over.reasoning_effort.is_some() {
            merged.reasoning_effort = over.reasoning_effort.clone();
        }
        if over.base_url.is_some() {
            merged.base_url = over.base_url.clone();
        }
        if over.temperature.is_some() {
            merged.temperature = over.temperature;
        }
        if over.max_tokens.is_some() {
            merged.max_tokens = over.max_tokens;
        }
        if over.default_context_window.is_some() {
            merged.default_context_window = over.default_context_window;
        }
        if over.tools.is_some() {
            merged.tools = over.tools.clone();
        }
        if over.mcp_servers.is_some() {
            merged.mcp_servers = over.mcp_servers.clone();
        }
        if over.skills.is_some() {
            merged.skills = over.skills.clone();
        }
        if over.sandbox.is_some() {
            merged.sandbox = over.sandbox;
        }
        if over.telemetry.is_some() {
            merged.telemetry = over.telemetry;
        }
        merged
    }
}

fn require_non_empty(field: &str, value: &str, max_length: usize) -> Result<()> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return Err(ConfigError::validation(
            field,
            "the value must not be empty",
        ));
    }
    if trimmed.chars().count() > max_length {
        return Err(ConfigError::validation(
            field,
            format!("the value must hold at most {max_length} characters"),
        ));
    }
    Ok(())
}

fn validate_name_list(field: &str, values: &[String]) -> Result<()> {
    let mut seen = BTreeSet::new();
    for value in values {
        require_non_empty(field, value, 128)?;
        if !seen.insert(value.clone()) {
            return Err(ConfigError::validation(
                field,
                format!("\"{value}\" is listed twice"),
            ));
        }
    }
    Ok(())
}

fn validate_base_url(field: &str, value: &str) -> Result<()> {
    let trimmed = value.trim();
    let rest = if let Some(rest) = trimmed.strip_prefix("https://") {
        rest
    } else if let Some(rest) = trimmed.strip_prefix("http://") {
        rest
    } else {
        return Err(ConfigError::validation(
            field,
            "the URL must start with http:// or https://",
        ));
    };
    if rest.is_empty() {
        return Err(ConfigError::validation(field, "the URL must name a host"));
    }
    if trimmed.contains('?') || trimmed.contains('#') {
        return Err(ConfigError::validation(
            field,
            "the URL must carry neither a query nor a fragment",
        ));
    }
    let authority = rest.split('/').next().unwrap_or_default();
    if authority.contains('@') {
        return Err(ConfigError::validation(
            field,
            "the URL must not embed credentials",
        ));
    }
    Ok(())
}

/// Where each durable layer lives.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SettingsPaths {
    /// Deployment-wide document, when the deployment has one.
    pub global: Option<PathBuf>,
    /// Per-user document.
    pub home: PathBuf,
    /// Per-profile document.
    pub profile: PathBuf,
    /// Per-session document, when the session persists its overrides.
    pub session: Option<PathBuf>,
}

impl SettingsPaths {
    /// The default layout under one harness home.
    pub fn for_home(home: impl Into<PathBuf>) -> Self {
        let home = home.into();
        Self {
            global: None,
            profile: home.join("profiles").join("default").join("settings.yaml"),
            home: home.join("settings.yaml"),
            session: None,
        }
    }

    /// The default layout under the user's harness home (`~/.novidia`).
    pub fn default_home() -> Result<Self> {
        let home = dirs::home_dir()
            .ok_or_else(|| {
                ConfigError::validation(
                    "settings.home",
                    "the user home directory could not be resolved",
                )
            })?
            .join(".novidia");
        Ok(Self::for_home(home))
    }

    /// Sets the profile document.
    pub fn with_profile(mut self, profile: impl Into<PathBuf>) -> Self {
        self.profile = profile.into();
        self
    }

    /// Sets the session document.
    pub fn with_session(mut self, session: impl Into<PathBuf>) -> Self {
        self.session = Some(session.into());
        self
    }

    /// Sets the deployment-wide document.
    pub fn with_global(mut self, global: impl Into<PathBuf>) -> Self {
        self.global = Some(global.into());
        self
    }

    /// The document backing one scope, when the scope is durable.
    pub fn path(&self, scope: SettingsScope) -> Option<&Path> {
        match scope {
            SettingsScope::Global => self.global.as_deref(),
            SettingsScope::Home => Some(&self.home),
            SettingsScope::Profile => Some(&self.profile),
            SettingsScope::Session => self.session.as_deref(),
        }
    }
}

/// A read or write command against the settings store.
#[derive(Debug, Clone, PartialEq)]
pub enum SettingsCommand {
    /// Read the resolved value of one field.
    Get {
        /// Field to read.
        field: SettingsField,
    },
    /// Write one field in one scope.
    Set {
        /// Scope to write.
        scope: SettingsScope,
        /// Field to write.
        field: SettingsField,
        /// Value to store.
        value: SettingsValue,
    },
    /// Remove one field from one scope.
    Unset {
        /// Scope to write.
        scope: SettingsScope,
        /// Field to remove.
        field: SettingsField,
    },
    /// List the fields one scope overrides.
    List {
        /// Scope to inspect.
        scope: SettingsScope,
    },
    /// List the declared schema.
    Schema,
    /// Remove every override of one scope.
    Reset {
        /// Scope to clear.
        scope: SettingsScope,
    },
}

/// The outcome of one settings command.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum SettingsCommandResult {
    /// A resolved field value.
    Value(SettingsValue),
    /// A flag telling whether the command changed anything.
    Changed(bool),
    /// The fields one scope overrides.
    Fields(Vec<SettingsField>),
    /// The declared schema.
    Schema(Vec<FieldSchema>),
}

/// The layered settings store.
#[derive(Debug)]
pub struct SettingsStore {
    paths: SettingsPaths,
    layers: BTreeMap<SettingsScope, SettingsLayer>,
    revision: u64,
}

impl SettingsStore {
    /// Opens the store and loads every durable layer.
    pub async fn open(paths: SettingsPaths) -> Result<Self> {
        let mut store = Self {
            paths,
            layers: BTreeMap::new(),
            revision: 0,
        };
        store.reload().await?;
        Ok(store)
    }

    /// The paths backing this store.
    pub fn paths(&self) -> &SettingsPaths {
        &self.paths
    }

    /// The monotonic revision of the store.
    pub fn revision(&self) -> u64 {
        self.revision
    }

    /// Re-reads every durable layer from disk.
    pub async fn reload(&mut self) -> Result<()> {
        self.layers.clear();
        for scope in SettingsScope::ALL {
            let layer = match self.paths.path(scope) {
                Some(path) => read_layer(path).await?,
                None => SettingsLayer::empty(),
            };
            self.layers.insert(scope, layer);
        }
        self.resolved()?;
        Ok(())
    }

    /// The layer of one scope.
    pub fn layer(&self, scope: SettingsScope) -> SettingsLayer {
        self.layers.get(&scope).cloned().unwrap_or_default()
    }

    /// The resolved configuration: defaults overridden by every layer.
    pub fn resolved(&self) -> Result<Settings> {
        let mut layer = SettingsLayer::empty();
        for scope in SettingsScope::ALL {
            if let Some(current) = self.layers.get(&scope) {
                layer = layer.merged_with(current);
            }
        }
        layer.validate()?;
        Ok(Settings {
            provider: layer
                .provider
                .unwrap_or_else(|| default_settings().provider),
            model: layer.model.unwrap_or_else(|| default_settings().model),
            reasoning_effort: layer.reasoning_effort,
            base_url: layer.base_url.or_else(|| default_settings().base_url),
            temperature: layer
                .temperature
                .unwrap_or_else(|| default_settings().temperature),
            max_tokens: layer
                .max_tokens
                .unwrap_or_else(|| default_settings().max_tokens),
            default_context_window: layer
                .default_context_window
                .unwrap_or_else(|| default_settings().default_context_window),
            tools: layer.tools.unwrap_or_else(|| default_settings().tools),
            mcp_servers: layer
                .mcp_servers
                .unwrap_or_else(|| default_settings().mcp_servers),
            skills: layer.skills.unwrap_or_else(|| default_settings().skills),
            sandbox: layer.sandbox.unwrap_or_else(|| default_settings().sandbox),
            telemetry: layer
                .telemetry
                .unwrap_or_else(|| default_settings().telemetry),
        })
    }

    /// The resolved value of one field.
    pub fn get(&self, field: SettingsField) -> Result<SettingsValue> {
        let resolved = self.resolved()?;
        Ok(match field {
            SettingsField::Provider => SettingsValue::String(resolved.provider),
            SettingsField::Model => SettingsValue::String(resolved.model),
            SettingsField::ReasoningEffort => resolved
                .reasoning_effort
                .map(SettingsValue::String)
                .unwrap_or(SettingsValue::String(String::new())),
            SettingsField::BaseUrl => resolved
                .base_url
                .map(SettingsValue::String)
                .unwrap_or(SettingsValue::String(String::new())),
            SettingsField::Temperature => SettingsValue::Float(f64::from(resolved.temperature)),
            SettingsField::MaxTokens => SettingsValue::Integer(i64::from(resolved.max_tokens)),
            SettingsField::DefaultContextWindow => {
                SettingsValue::Integer(i64::from(resolved.default_context_window))
            }
            SettingsField::Tools => SettingsValue::StringList(resolved.tools),
            SettingsField::McpServers => SettingsValue::Servers(resolved.mcp_servers),
            SettingsField::Skills => SettingsValue::StringList(resolved.skills),
            SettingsField::Sandbox => SettingsValue::String(resolved.sandbox.as_str().to_string()),
            SettingsField::Telemetry => SettingsValue::Bool(resolved.telemetry),
        })
    }

    /// Writes one field in one scope.
    ///
    /// The candidate resolution is validated before the document is replaced,
    /// so a rejected write never reaches the disk.
    pub async fn set(
        &mut self,
        scope: SettingsScope,
        field: SettingsField,
        value: SettingsValue,
    ) -> Result<()> {
        self.set_checked(scope, field, value, None).await
    }

    /// Writes one field, refusing the write when the store moved on.
    pub async fn set_checked(
        &mut self,
        scope: SettingsScope,
        field: SettingsField,
        value: SettingsValue,
        expected_revision: Option<u64>,
    ) -> Result<()> {
        self.check_revision(expected_revision)?;
        let mut candidate = self.layer(scope);
        candidate.set(field, value)?;
        candidate.validate()?;
        self.validate_resolution(scope, &candidate)?;
        self.commit(scope, candidate).await
    }

    /// Removes one field from one scope.
    pub async fn unset(&mut self, scope: SettingsScope, field: SettingsField) -> Result<()> {
        self.unset_checked(scope, field, None).await
    }

    /// Removes one field, refusing the write when the store moved on.
    pub async fn unset_checked(
        &mut self,
        scope: SettingsScope,
        field: SettingsField,
        expected_revision: Option<u64>,
    ) -> Result<()> {
        self.check_revision(expected_revision)?;
        let mut candidate = self.layer(scope);
        candidate.unset(field);
        self.commit(scope, candidate).await
    }

    /// Removes every override of one scope.
    pub async fn reset(&mut self, scope: SettingsScope) -> Result<()> {
        self.commit(scope, SettingsLayer::empty()).await
    }

    /// Executes one command.
    pub async fn execute(&mut self, command: SettingsCommand) -> Result<SettingsCommandResult> {
        match command {
            SettingsCommand::Get { field } => Ok(SettingsCommandResult::Value(self.get(field)?)),
            SettingsCommand::Set {
                scope,
                field,
                value,
            } => {
                self.set(scope, field, value).await?;
                Ok(SettingsCommandResult::Changed(true))
            }
            SettingsCommand::Unset { scope, field } => {
                self.unset(scope, field).await?;
                Ok(SettingsCommandResult::Changed(true))
            }
            SettingsCommand::List { scope } => {
                let layer = self.layer(scope);
                let fields = SettingsField::ALL
                    .into_iter()
                    .filter(|field| layer.get(*field).is_some())
                    .collect();
                Ok(SettingsCommandResult::Fields(fields))
            }
            SettingsCommand::Schema => Ok(SettingsCommandResult::Schema(schema())),
            SettingsCommand::Reset { scope } => {
                self.reset(scope).await?;
                Ok(SettingsCommandResult::Changed(true))
            }
        }
    }

    fn check_revision(&self, expected_revision: Option<u64>) -> Result<()> {
        match expected_revision {
            Some(expected) if expected != self.revision => Err(ConfigError::Conflict {
                expected,
                actual: self.revision,
            }),
            _ => Ok(()),
        }
    }

    fn validate_resolution(&self, scope: SettingsScope, candidate: &SettingsLayer) -> Result<()> {
        let mut layer = SettingsLayer::empty();
        for current in SettingsScope::ALL {
            let current_layer = if current == scope {
                candidate.clone()
            } else {
                self.layer(current)
            };
            layer = layer.merged_with(&current_layer);
        }
        layer.validate()?;
        Ok(())
    }

    async fn commit(&mut self, scope: SettingsScope, layer: SettingsLayer) -> Result<()> {
        match self.paths.path(scope) {
            Some(path) => {
                if layer.is_empty() {
                    match tokio::fs::remove_file(path).await {
                        Ok(()) => {}
                        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                        Err(error) => return Err(ConfigError::io(path, error)),
                    }
                } else {
                    let contents = render_layer(path, &layer)?;
                    fs::write_atomic(path, &contents, 0o600).await?;
                }
            }
            None => {
                // A scope without a document (the session of a non-persistent
                // run, or a deployment without a global layer) lives in memory.
                if scope == SettingsScope::Global && self.paths.global.is_none() {
                    return Err(ConfigError::validation(
                        "scope",
                        "the global scope has no document in this deployment",
                    ));
                }
            }
        }
        self.layers.insert(scope, layer);
        self.revision = self.revision.wrapping_add(1);
        tracing::debug!(scope = scope.label(), "settings layer updated");
        Ok(())
    }
}

/// Reads one layer document.
async fn read_layer(path: &Path) -> Result<SettingsLayer> {
    let Some(text) = fs::read_optional(path).await? else {
        return Ok(SettingsLayer::empty());
    };
    if text.trim().is_empty() {
        return Ok(SettingsLayer::empty());
    }
    let layer: SettingsLayer = if path
        .extension()
        .is_some_and(|extension| extension == "json")
    {
        serde_json::from_str(&text).map_err(|error| ConfigError::Parse {
            path: path.to_path_buf(),
            message: error.to_string(),
        })?
    } else {
        serde_yaml::from_str(&text).map_err(|error| ConfigError::Parse {
            path: path.to_path_buf(),
            message: error.to_string(),
        })?
    };
    layer.validate()?;
    Ok(layer)
}

/// Renders one layer document in the format its extension asks for.
fn render_layer(path: &Path, layer: &SettingsLayer) -> Result<String> {
    if path
        .extension()
        .is_some_and(|extension| extension == "json")
    {
        serde_json::to_string_pretty(layer)
            .map(|mut text| {
                text.push('\n');
                text
            })
            .map_err(|error| ConfigError::Serialize {
                what: path.display().to_string(),
                message: error.to_string(),
            })
    } else {
        serde_yaml::to_string(layer).map_err(|error| ConfigError::Serialize {
            what: path.display().to_string(),
            message: error.to_string(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layers_merge_field_by_field() {
        let base = SettingsLayer {
            provider: Some("deepseek".to_string()),
            model: Some("deepseek-v4-pro".to_string()),
            ..SettingsLayer::empty()
        };
        let over = SettingsLayer {
            model: Some("deepseek-v4-flash".to_string()),
            telemetry: Some(true),
            ..SettingsLayer::empty()
        };
        let merged = base.merged_with(&over);
        assert_eq!(merged.provider.as_deref(), Some("deepseek"));
        assert_eq!(merged.model.as_deref(), Some("deepseek-v4-flash"));
        assert_eq!(merged.telemetry, Some(true));
    }

    #[test]
    fn validation_refuses_out_of_range_values() {
        let mut layer = SettingsLayer::empty();
        let failure = layer
            .set(SettingsField::Temperature, SettingsValue::Float(3.0))
            .expect_err("the temperature is refused");
        assert!(matches!(failure, ConfigError::Validation { .. }));

        let failure = layer
            .set(
                SettingsField::ReasoningEffort,
                SettingsValue::String("extreme".to_string()),
            )
            .expect_err("the reasoning effort is refused");
        assert!(matches!(failure, ConfigError::Validation { .. }));

        let failure = layer
            .set(
                SettingsField::BaseUrl,
                SettingsValue::String("https://user:secret@example.test".to_string()),
            )
            .expect_err("the URL with credentials is refused");
        assert!(matches!(failure, ConfigError::Validation { .. }));
    }

    #[test]
    fn values_parse_from_text() {
        assert_eq!(
            SettingsValue::parse(SettingsField::MaxTokens, " 4096 ").expect("the value parses"),
            SettingsValue::Integer(4096)
        );
        assert_eq!(
            SettingsValue::parse(SettingsField::Tools, "shell, web").expect("the value parses"),
            SettingsValue::StringList(vec!["shell".to_string(), "web".to_string()])
        );
        assert!(SettingsValue::parse(SettingsField::Telemetry, "maybe").is_err());
    }

    #[test]
    fn the_schema_declares_every_field() {
        let declared = schema();
        assert_eq!(declared.len(), SettingsField::ALL.len());
        assert!(
            declared
                .iter()
                .any(|field| field.field == SettingsField::Provider)
        );
    }
}
