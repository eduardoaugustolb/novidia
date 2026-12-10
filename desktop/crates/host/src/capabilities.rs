use std::sync::Arc;

use serde::{Deserialize, Serialize};

use crate::planner::{InMemoryPlannerProvider, PlannerProvider, PlannerStateResponse};

/// Transporte usado por um servidor MCP.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum McpTransport {
    /// Processo local iniciado pelo host.
    Stdio,
    /// Servidor HTTP.
    Http,
    /// Servidor SSE.
    Sse,
}

/// Estado de conexão de um servidor MCP.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum McpStatus {
    /// Conectado e pronto para uso.
    Connected,
    /// Desconectado.
    Disconnected,
    /// Falhou ao conectar ou listar ferramentas.
    Error,
    /// Estado ainda desconhecido.
    Unknown,
}

/// Uma skill exposta pelo harness.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct SkillInfo {
    /// Nome da skill.
    pub name: String,
    /// Descrição curta da skill.
    pub description: String,
    /// Origem da skill (pacote, diretório ou registro).
    pub source: String,
    /// Indica se a skill está habilitada.
    pub enabled: bool,
    /// Indica se o usuário pode invocar a skill diretamente.
    #[serde(default)]
    pub user_invocable: bool,
    /// Caminho da skill no disco, quando conhecido.
    pub path: String,
}

/// Um servidor MCP exposto pelo harness.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct McpServerInfo {
    /// Nome do servidor.
    pub name: String,
    /// Transporte usado para falar com o servidor.
    pub transport: McpTransport,
    /// Comando executado no transporte `stdio`; vazio nos demais.
    pub command: String,
    /// URL do servidor nos transportes `http` e `sse`; vazia no `stdio`.
    pub url: String,
    /// Estado atual da conexão.
    pub status: McpStatus,
    /// Nomes das ferramentas publicadas pelo servidor.
    pub tools: Vec<String>,
}

/// Uma ferramenta exposta pelo harness.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct ToolInfo {
    /// Nome da ferramenta.
    pub name: String,
    /// Descrição curta da ferramenta.
    pub description: String,
    /// Origem da ferramenta (skill, servidor MCP ou built-in).
    pub source: String,
}

/// Resposta de `GET /skills`.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct SkillsResponse {
    /// Skills disponíveis.
    pub skills: Vec<SkillInfo>,
}

/// Resposta de `GET /mcp/servers`.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct McpServersResponse {
    /// Servidores MCP disponíveis.
    pub servers: Vec<McpServerInfo>,
}

/// Resposta de `GET /tools`.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct ToolsResponse {
    /// Ferramentas disponíveis.
    pub tools: Vec<ToolInfo>,
}

/// Fornece as skills conhecidas pelo harness.
#[async_trait::async_trait]
pub trait SkillProvider: Send + Sync + 'static {
    /// Lista as skills disponíveis.
    fn skills(&self) -> Vec<SkillInfo>;

    /// Lista as skills do workspace solicitado quando há configuração por projeto.
    async fn skills_for(&self, _workspace: &std::path::Path) -> Vec<SkillInfo> {
        self.skills()
    }
}

/// Fornece os servidores MCP conhecidos pelo harness.
pub trait McpProvider: Send + Sync + 'static {
    /// Lista os servidores MCP disponíveis.
    fn mcp_servers(&self) -> Vec<McpServerInfo>;

    fn mcp_servers_for(&self, _workspace: &std::path::Path) -> Vec<McpServerInfo> {
        self.mcp_servers()
    }
}

/// Fornece o catálogo de ferramentas conhecido pelo harness.
pub trait ToolCatalogProvider: Send + Sync + 'static {
    /// Lista as ferramentas disponíveis.
    fn tools(&self) -> Vec<ToolInfo>;
}

/// Provider de skills vazio, usado como implementação default.
#[derive(Clone, Copy, Debug, Default)]
pub struct InMemorySkillProvider;

impl SkillProvider for InMemorySkillProvider {
    fn skills(&self) -> Vec<SkillInfo> {
        Vec::new()
    }
}

/// Provider de servidores MCP vazio, usado como implementação default.
#[derive(Clone, Copy, Debug, Default)]
pub struct InMemoryMcpProvider;

impl McpProvider for InMemoryMcpProvider {
    fn mcp_servers(&self) -> Vec<McpServerInfo> {
        Vec::new()
    }
}

/// Provider do catálogo de ferramentas vazio, usado como implementação default.
#[derive(Clone, Copy, Debug, Default)]
pub struct InMemoryToolCatalogProvider;

impl ToolCatalogProvider for InMemoryToolCatalogProvider {
    fn tools(&self) -> Vec<ToolInfo> {
        Vec::new()
    }
}

/// Conjunto de providers usados pelas rotas de capacidades do host.
#[derive(Clone)]
pub struct HostCapabilities {
    /// Provider de skills.
    pub skills: Arc<dyn SkillProvider>,
    /// Provider de servidores MCP.
    pub mcp: Arc<dyn McpProvider>,
    /// Provider do catálogo de ferramentas.
    pub tools: Arc<dyn ToolCatalogProvider>,
    /// Provider do estado do planner.
    pub planner: Arc<dyn PlannerProvider>,
}

impl HostCapabilities {
    /// Monta as capabilities com os providers informados.
    pub fn new(
        skills: Arc<dyn SkillProvider>,
        mcp: Arc<dyn McpProvider>,
        tools: Arc<dyn ToolCatalogProvider>,
    ) -> Self {
        HostCapabilities {
            skills,
            mcp,
            tools,
            planner: Arc::new(InMemoryPlannerProvider),
        }
    }

    /// Monta as capabilities com os providers informados, incluindo o
    /// provider do planner.
    pub fn new_with_planner(
        skills: Arc<dyn SkillProvider>,
        mcp: Arc<dyn McpProvider>,
        tools: Arc<dyn ToolCatalogProvider>,
        planner: Arc<dyn PlannerProvider>,
    ) -> Self {
        HostCapabilities {
            skills,
            mcp,
            tools,
            planner,
        }
    }

    /// Substitui o provider do planner pelas capabilities já montadas.
    pub fn with_planner(mut self, planner: Arc<dyn PlannerProvider>) -> Self {
        self.planner = planner;
        self
    }

    /// Skills disponíveis segundo o provider configurado.
    pub fn skills(&self) -> Vec<SkillInfo> {
        self.skills.skills()
    }

    /// Servidores MCP disponíveis segundo o provider configurado.
    pub fn mcp_servers(&self) -> Vec<McpServerInfo> {
        self.mcp.mcp_servers()
    }

    /// Ferramentas disponíveis segundo o provider configurado.
    pub fn tools(&self) -> Vec<ToolInfo> {
        self.tools.tools()
    }

    /// Estado do planner segundo o provider configurado.
    pub fn planner_state(&self) -> PlannerStateResponse {
        self.planner.state()
    }
}

impl Default for HostCapabilities {
    fn default() -> Self {
        HostCapabilities::new(
            Arc::new(InMemorySkillProvider),
            Arc::new(InMemoryMcpProvider),
            Arc::new(InMemoryToolCatalogProvider),
        )
    }
}
