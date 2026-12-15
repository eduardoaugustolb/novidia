//! Integração do cliente MCP com o runtime do harness.
//!
//! O runtime lê a configuração de servidores MCP da home e do workspace,
//! sobe cada servidor em um supervisor, publica as tools dos servidores no
//! registro de tools da sessão com o nome público `mcp__<servidor>__<tool>` e
//! expõe o estado de cada conexão para a UI nativa.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use ivvo_agent::{Tool, ToolContext, ToolError, ToolOutput, ToolRegistry};
use ivvo_mcp::hash::public_tool_name;
use ivvo_mcp::{ConnectionState, McpConfigFile, McpError, McpRegistry, ServerConfig};
use serde::Serialize;

/// Deadline given to a MCP server to answer the first connection attempt.
const STARTUP_TIMEOUT_SECONDS: u64 = 3;

/// Teto de tools MCP expostas ao modelo por sessão.
///
/// Um servidor pode anunciar centenas de tools; sem teto, os schemas
/// dominam o prompt e modelos menores se perdem entre nomes parecidos.
pub const MAX_MCP_TOOLS_PER_SESSION: usize = 64;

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
    /// Project configuration takes precedence over global configuration.
    /// A server that refuses to connect is logged and skipped: the
    /// harness keeps running with the servers that did connect.
    pub async fn load(home: &Path, workspace: &Path) -> Result<Self, McpError> {
        let mut registry = McpRegistry::new();
        let mut servers = Vec::new();

        for (name, config) in configurations(home, workspace) {
            servers.push(descriptor(&name, &config));
            registry.register_config(&name, config).await?;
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
        // Lista as tools de todos os servidores em paralelo: antes era um
        // round-trip sequencial por servidor a cada spawn de sessão. O
        // registro continua na ordem configurada (determinístico).
        let listings = futures::future::join_all(self.servers.iter().filter_map(|server| {
            let connection = self.registry.connection(&server.name)?;
            Some(async move { (server.name.as_str(), connection.list_tools().await) })
        }))
        .await;

        let mut registered = 0;
        for (server_name, listing) in listings {
            let Some(server) = self.servers.iter().find(|s| s.name == server_name) else {
                continue;
            };
            let mut tools = match listing {
                Ok(tools) => tools,
                Err(error) => {
                    tracing::warn!(server = %server.name, %error, "não foi possível listar as tools MCP");
                    continue;
                }
            };
            tools.sort_by(|left, right| left.name.cmp(&right.name));
            for tool in tools {
                if registered >= MAX_MCP_TOOLS_PER_SESSION {
                    tracing::warn!(
                        server = %server.name,
                        registered,
                        cap = MAX_MCP_TOOLS_PER_SESSION,
                        "limite de tools MCP por sessão atingido; tools restantes ignoradas"
                    );
                    return registered;
                }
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

pub(crate) fn configured_servers(home: &Path, workspace: &Path) -> Vec<ServerDescriptor> {
    configurations(home, workspace)
        .into_iter()
        .map(|(name, config)| descriptor(&name, &config))
        .collect()
}

fn configurations(
    home: &Path,
    workspace: &Path,
) -> std::collections::BTreeMap<String, ServerConfig> {
    let mut servers = std::collections::BTreeMap::new();
    for path in config_candidates(home, workspace) {
        if !path.is_file() {
            continue;
        }
        match McpConfigFile::from_path(&path).and_then(|file| file.resolve()) {
            Ok(configs) => {
                for (name, mut config) in configs {
                    if let ServerConfig::Stdio(stdio) = &mut config {
                        stdio.cwd = Some(match stdio.cwd.take() {
                            Some(cwd) => workspace.join(cwd),
                            None => workspace.to_path_buf(),
                        });
                    }
                    servers.entry(name).or_insert(config);
                }
            }
            Err(error) => {
                tracing::warn!(path = %path.display(), %error, "configuração MCP inválida")
            }
        }
    }
    servers
}

fn config_candidates(home: &Path, workspace: &Path) -> Vec<PathBuf> {
    let mut files: Vec<_> = crate::config_scope::roots(home, workspace)
        .into_iter()
        .rev()
        .flat_map(|root| [root.join("mcp.json"), root.join("mcp.yaml")])
        .collect();
    files.extend([workspace.join(".mcp.json"), workspace.join(".mcp.yaml")]);
    files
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
                ivvo_mcp::HttpTransportMode::Streamable => "http".to_owned(),
                ivvo_mcp::HttpTransportMode::Sse => "sse".to_owned(),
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
