//! Integração do cliente MCP com o runtime do harness.
//!
//! O runtime lê a configuração de servidores MCP da home e do workspace,
//! sobe cada servidor em um supervisor, publica as tools dos servidores no
//! registro de tools da sessão com o nome público `mcp__<servidor>__<tool>` e
//! expõe o estado de cada conexão para a UI nativa.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use novidia_agent::{Tool, ToolContext, ToolError, ToolOutput, ToolRegistry};
use novidia_mcp::hash::public_tool_name;
use novidia_mcp::{ConnectionState, McpConfigFile, McpError, McpRegistry, ServerConfig};
use serde::Serialize;

/// Deadline given to a MCP server to answer the first connection attempt.
const STARTUP_TIMEOUT_SECONDS: u64 = 3;

/// Static description of one configured MCP server.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct ServerDescriptor {
    /// Name of the server inside the registry.
    pub name: String,
    /// Transport used to reach the server: `stdio`, `http` or `sse`.
    pub transport: String,
    /// Executable of a stdio server.
    pub command: Option<String>,
    /// Endpoint of an HTTP or SSE server.
    pub url: Option<String>,
}

/// Observable state of one MCP server.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct ServerStatus {
    /// Name of the server.
    pub name: String,
    /// Transport used to reach the server.
    pub transport: String,
    /// Executable of a stdio server.
    pub command: Option<String>,
    /// Endpoint of an HTTP or SSE server.
    pub url: Option<String>,
    /// One of `connected`, `connecting`, `disconnected`, `error` or `unknown`.
    pub status: String,
    /// Names of the tools advertised by the server.
    pub tools: Vec<String>,
}

/// The MCP servers supervised by the harness.
#[derive(Clone)]
pub struct McpRuntime {
    registry: Arc<McpRegistry>,
    servers: Arc<Vec<ServerDescriptor>>,
}

impl McpRuntime {
    /// A runtime without any MCP server.
    pub fn empty() -> Self {
        McpRuntime {
            registry: Arc::new(McpRegistry::new()),
            servers: Arc::new(Vec::new()),
        }
    }

    /// Reads the MCP configuration and starts every declared server.
    ///
    /// The configuration is looked up in `$NOVIDIA_HOME/mcp.json` and in
    /// `<workspace>/.mcp.json`; the home file wins when both declare the same
    /// server. A server that refuses to connect is logged and skipped: the
    /// harness keeps running with the servers that did connect.
    pub async fn load(home: &Path, workspace: &Path) -> Result<Self, McpError> {
        let mut registry = McpRegistry::new();
        let mut servers = Vec::new();

        for path in config_candidates(home, workspace) {
            if !path.is_file() {
                continue;
            }
            let file = McpConfigFile::from_path(&path)?;
            for (name, config) in file.resolve()? {
                if registry.configs().contains_key(&name) {
                    continue;
                }
                registry.register_config(&name, config.clone()).await?;
                servers.push(descriptor(&name, &config));
            }
        }

        let runtime = McpRuntime {
            registry: Arc::new(registry),
            servers: Arc::new(servers),
        };
        runtime.start_all().await;
        Ok(runtime)
    }

    /// Starts every registered server, ignoring the ones that fail.
    ///
    /// The servers are started concurrently and each one gets a short startup
    /// deadline: a server that is unreachable must not hold the boot of the
    /// harness hostage.
    async fn start_all(&self) {
        let mut pending = Vec::new();
        for server in self.servers.iter() {
            let Some(connection) = self.registry.connection(&server.name) else {
                continue;
            };
            connection
                .set_startup_timeout(std::time::Duration::from_secs(STARTUP_TIMEOUT_SECONDS))
                .await;
            pending.push((server.name.clone(), connection.start()));
        }
        for (name, result) in futures::future::join_all(
            pending
                .into_iter()
                .map(|(name, start)| async move { (name, start.await) }),
        )
        .await
        {
            if let Err(error) = result {
                tracing::warn!(server = %name, %error, "não foi possível iniciar o servidor MCP");
            }
        }
    }

    /// Stops every registered server.
    pub async fn stop_all(&self) {
        self.registry.stop_all().await;
    }

    /// Whether the harness has no MCP server at all.
    pub fn is_empty(&self) -> bool {
        self.servers.is_empty()
    }

    /// The configured servers.
    pub fn servers(&self) -> &[ServerDescriptor] {
        &self.servers
    }

    /// The state of every server, with the tools it advertises.
    pub async fn statuses(&self) -> Vec<ServerStatus> {
        let mut statuses = Vec::with_capacity(self.servers.len());
        for server in self.servers.iter() {
            let (status, tools) = match self.registry.connection(&server.name) {
                Some(connection) => {
                    let state = connection.state().await;
                    let tools = connection
                        .list_tools()
                        .await
                        .map(|tools| tools.into_iter().map(|tool| tool.name).collect())
                        .unwrap_or_default();
                    (status_label(&state), tools)
                }
                None => ("unknown".to_owned(), Vec::new()),
            };
            statuses.push(ServerStatus {
                name: server.name.clone(),
                transport: server.transport.clone(),
                command: server.command.clone(),
                url: server.url.clone(),
                status,
                tools,
            });
        }
        statuses
    }

    /// Registers the tools of every connected server in an agent tool registry.
    ///
    /// Returns the number of tools registered. A server that is disconnected
    /// simply contributes no tool.
    pub async fn register_tools(&self, registry: &ToolRegistry) -> usize {
        let mut registered = 0;
        for server in self.servers.iter() {
            let Some(connection) = self.registry.connection(&server.name) else {
                continue;
            };
            let tools = match connection.list_tools().await {
                Ok(tools) => tools,
                Err(error) => {
                    tracing::warn!(server = %server.name, %error, "não foi possível listar as tools MCP");
                    continue;
                }
            };
            for tool in tools {
                let bridge = McpTool::new(
                    Arc::clone(&self.registry),
                    server.name.clone(),
                    tool.name.clone(),
                    tool.description.clone(),
                    tool.input_schema.clone(),
                );
                match registry.register(Arc::new(bridge)) {
                    Ok(_) => registered += 1,
                    Err(error) => {
                        tracing::warn!(server = %server.name, %error, "tool MCP duplicada");
                    }
                }
            }
        }
        registered
    }
}

fn config_candidates(home: &Path, workspace: &Path) -> Vec<PathBuf> {
    vec![
        home.join("mcp.json"),
        home.join("mcp.yaml"),
        workspace.join(".mcp.json"),
        workspace.join(".mcp.yaml"),
    ]
}

fn descriptor(name: &str, config: &ServerConfig) -> ServerDescriptor {
    match config {
        ServerConfig::Stdio(config) => ServerDescriptor {
            name: name.to_owned(),
            transport: "stdio".to_owned(),
            command: Some(config.command.clone()),
            url: None,
        },
        ServerConfig::Http(config) => ServerDescriptor {
            name: name.to_owned(),
            transport: match config.mode {
                novidia_mcp::HttpTransportMode::Streamable => "http".to_owned(),
                novidia_mcp::HttpTransportMode::Sse => "sse".to_owned(),
            },
            command: None,
            url: Some(config.url.clone()),
        },
    }
}

fn status_label(state: &ConnectionState) -> String {
    match state {
        ConnectionState::Connected { .. } => "connected".to_owned(),
        ConnectionState::Connecting => "connecting".to_owned(),
        ConnectionState::Reconnecting { .. } => "disconnected".to_owned(),
        ConnectionState::Failed { .. } => "error".to_owned(),
        ConnectionState::Closed => "disconnected".to_owned(),
    }
}

/// One MCP tool exposed to the agent.
struct McpTool {
    registry: Arc<McpRegistry>,
    server: String,
    tool: String,
    public_name: String,
    description: String,
    schema: serde_json::Value,
}

impl McpTool {
    fn new(
        registry: Arc<McpRegistry>,
        server: String,
        tool: String,
        description: Option<String>,
        schema: serde_json::Value,
    ) -> Self {
        let description =
            description.unwrap_or_else(|| format!("MCP tool `{tool}` do servidor `{server}`"));
        let public_name = public_tool_name(&server, &tool);
        Self {
            registry,
            server,
            tool,
            public_name,
            description,
            schema,
        }
    }
}

#[async_trait::async_trait]
impl Tool for McpTool {
    fn name(&self) -> &str {
        &self.public_name
    }

    fn description(&self) -> &str {
        &self.description
    }

    fn parameters_schema(&self) -> serde_json::Value {
        self.schema.clone()
    }

    async fn execute(
        &self,
        arguments: serde_json::Value,
        _context: ToolContext,
    ) -> Result<ToolOutput, ToolError> {
        let connection = self.registry.connection(&self.server).ok_or_else(|| {
            ToolError::new(format!("servidor MCP `{}` desconhecido", self.server))
        })?;
        let result = connection
            .call_tool(&self.tool, arguments)
            .await
            .map_err(|error| ToolError::new(error.to_string()))?;
        if result.is_error {
            return Err(ToolError::new(result.text()));
        }
        Ok(ToolOutput::text(result.text()))
    }
}
