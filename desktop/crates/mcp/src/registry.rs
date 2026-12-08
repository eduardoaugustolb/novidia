//! The MCP registry: several servers, one aggregated tool map.

use std::collections::BTreeMap;
use std::path::Path;

use anyhow::Context;

use crate::config::{McpConfigFile, ServerConfig, ServerEntry};
use crate::error::{McpError, McpResult};
use crate::hash::public_tool_name;
use crate::schema::McpToolSchema;
use crate::supervisor::{McpConnection, ReconnectPolicy};
use crate::types::Tool;

/// A server name must be usable inside a public tool name.
const SERVER_NAME_MAX_LENGTH: usize = 32;

/// A registry of MCP servers.
///
/// Each server is supervised on its own; the registry aggregates their tools
/// under the public names `mcp__<server>__<tool>`.
#[derive(Default)]
pub struct McpRegistry {
    configs: BTreeMap<String, ServerConfig>,
    connections: BTreeMap<String, McpConnection>,
    policy: ReconnectPolicy,
}

impl McpRegistry {
    /// Create an empty registry with the default reconnect policy.
    pub fn new() -> Self {
        McpRegistry {
            configs: BTreeMap::new(),
            connections: BTreeMap::new(),
            policy: ReconnectPolicy::default(),
        }
    }

    /// Create an empty registry with the given reconnect policy.
    pub fn with_policy(policy: ReconnectPolicy) -> Self {
        McpRegistry {
            configs: BTreeMap::new(),
            connections: BTreeMap::new(),
            policy,
        }
    }

    /// The reconnect policy applied to newly registered servers.
    pub fn policy(&self) -> ReconnectPolicy {
        self.policy
    }

    /// Register one server described by a configuration entry.
    pub async fn register(&mut self, name: &str, entry: ServerEntry) -> McpResult<()> {
        validate_server_name(name)?;
        let config = entry.resolve()?;
        self.register_config(name, config).await
    }

    /// Register one server with an already resolved transport configuration.
    pub async fn register_config(&mut self, name: &str, config: ServerConfig) -> McpResult<()> {
        validate_server_name(name)?;
        if self.connections.contains_key(name) {
            return Err(McpError::Registry(format!(
                "the MCP server `{name}` is already registered"
            )));
        }
        let connection = McpConnection::new(name, config.clone(), self.policy);
        self.connections.insert(name.to_string(), connection);
        self.configs.insert(name.to_string(), config);
        Ok(())
    }

    /// Register every server of a configuration file.
    pub async fn register_file(&mut self, file: &McpConfigFile) -> McpResult<()> {
        for (name, entry) in &file.servers {
            if !entry.is_enabled() {
                tracing::info!(
                    target: "novidia_mcp::registry",
                    server = %name,
                    "the MCP server is disabled in its configuration"
                );
                continue;
            }
            self.register(name, entry.clone()).await?;
        }
        Ok(())
    }

    /// The resolved transport configuration of every registered server.
    pub fn configs(&self) -> &BTreeMap<String, ServerConfig> {
        &self.configs
    }

    /// Read a configuration file and register every server it declares.
    ///
    /// The file may be JSON or YAML and may hold its servers under
    /// `mcpServers`, `mcp_servers` or `servers`.
    pub async fn register_path(&mut self, path: &Path) -> anyhow::Result<()> {
        let file = McpConfigFile::from_path(path).with_context(|| {
            format!("could not read the MCP configuration `{}`", path.display())
        })?;
        self.register_file(&file).await?;
        Ok(())
    }

    /// The names of the registered servers.
    pub fn server_names(&self) -> Vec<String> {
        self.connections.keys().cloned().collect()
    }

    /// The connection of one registered server.
    pub fn connection(&self, name: &str) -> Option<&McpConnection> {
        self.connections.get(name)
    }

    /// Start every registered server.
    ///
    /// The first server that refuses to connect aborts the whole start, after
    /// the servers that already connected are stopped again.
    pub async fn start_all(&self) -> McpResult<()> {
        for (name, connection) in &self.connections {
            if let Err(error) = connection.start().await {
                self.stop_all().await;
                return Err(McpError::Registry(format!(
                    "the MCP server `{name}` could not be started: {error}"
                )));
            }
        }
        Ok(())
    }

    /// Stop every registered server.
    pub async fn stop_all(&self) {
        for connection in self.connections.values() {
            connection.stop().await;
        }
    }

    /// Aggregate the tools of every connected server.
    ///
    /// The key is the public tool name and the value names the server that
    /// owns the tool together with the tool itself.
    pub async fn aggregate_tools(&self) -> BTreeMap<String, (String, Tool)> {
        let mut aggregated: BTreeMap<String, (String, Tool)> = BTreeMap::new();
        for (name, connection) in &self.connections {
            let tools = match connection.list_tools().await {
                Ok(tools) => tools,
                Err(error) => {
                    tracing::warn!(
                        target: "novidia_mcp::registry",
                        server = %name,
                        error = %error,
                        "the tools of the MCP server could not be listed"
                    );
                    continue;
                }
            };
            for tool in tools {
                let public_name = public_tool_name(name, &tool.name);
                if aggregated.contains_key(&public_name) {
                    tracing::warn!(
                        target: "novidia_mcp::registry",
                        server = %name,
                        tool = %tool.name,
                        "another MCP server already offers a tool with this public name"
                    );
                    continue;
                }
                aggregated.insert(public_name, (name.clone(), tool));
            }
        }
        aggregated
    }

    /// The schemas of every aggregated tool, ready for the agent registry.
    pub async fn tool_schemas(&self) -> BTreeMap<String, McpToolSchema> {
        let mut schemas = BTreeMap::new();
        for (public_name, (server, tool)) in self.aggregate_tools().await {
            schemas.insert(public_name, McpToolSchema::from_tool(&server, &tool));
        }
        schemas
    }
}

fn validate_server_name(name: &str) -> McpResult<()> {
    if name.is_empty() || name.len() > SERVER_NAME_MAX_LENGTH {
        return Err(McpError::Registry(format!(
            "the MCP server name `{name}` must hold 1 to {SERVER_NAME_MAX_LENGTH} characters"
        )));
    }
    if !name
        .chars()
        .all(|character| character.is_ascii_alphanumeric() || character == '_' || character == '-')
    {
        return Err(McpError::Registry(format!(
            "the MCP server name `{name}` may only hold letters, digits, `_` and `-`"
        )));
    }
    Ok(())
}
