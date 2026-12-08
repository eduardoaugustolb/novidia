use std::path::PathBuf;
use std::sync::Arc;

use novidia_agent::ToolRegistry;
use novidia_cordis::{
    CordisError, Plugin, PluginEntry, PluginResolver, Result as CordisResult, SetupContext,
};
use novidia_llm::LlmAdapter;
use novidia_session::SessionStore;
use novidia_skill::SkillCatalog;
use novidia_tools::{Tool as WorkspaceTool, ToolContext, ToolRegistry as WorkspaceToolRegistry};

pub struct LlmPlugin {
    adapter: Arc<dyn LlmAdapter>,
}

impl LlmPlugin {
    pub fn new(adapter: Arc<dyn LlmAdapter>) -> Self {
        Self { adapter }
    }
}

impl Plugin for LlmPlugin {
    fn name(&self) -> &str {
        "llm"
    }

    fn setup(&self, ctx: &mut SetupContext) -> CordisResult<()> {
        ctx.provide(Arc::clone(&self.adapter));
        ctx.effect(|| tracing::debug!("llm adapter released"));
        Ok(())
    }
}

pub struct SessionPlugin {
    store: SessionStore,
}

impl SessionPlugin {
    pub fn new(store: SessionStore) -> Self {
        Self { store }
    }
}

impl Plugin for SessionPlugin {
    fn name(&self) -> &str {
        "session"
    }

    fn setup(&self, ctx: &mut SetupContext) -> CordisResult<()> {
        ctx.provide(self.store.clone());
        ctx.effect(|| tracing::debug!("session store released"));
        Ok(())
    }
}

pub struct SkillPlugin {
    catalog: SkillCatalog,
}

impl SkillPlugin {
    pub fn new(catalog: SkillCatalog) -> Self {
        Self { catalog }
    }
}

impl Plugin for SkillPlugin {
    fn name(&self) -> &str {
        "skill"
    }

    fn setup(&self, ctx: &mut SetupContext) -> CordisResult<()> {
        ctx.provide(self.catalog.clone());
        ctx.effect(|| tracing::debug!("skill catalog released"));
        Ok(())
    }
}

pub struct ToolsPlugin {
    workspace_tools: Arc<WorkspaceToolRegistry>,
    agent_tools: ToolRegistry,
    tool_context: ToolContext,
}

impl ToolsPlugin {
    pub fn new(
        workspace_tools: Arc<WorkspaceToolRegistry>,
        agent_tools: ToolRegistry,
        tool_context: ToolContext,
    ) -> Self {
        Self {
            workspace_tools,
            agent_tools,
            tool_context,
        }
    }
}

impl Plugin for ToolsPlugin {
    fn name(&self) -> &str {
        "tools"
    }

    fn setup(&self, ctx: &mut SetupContext) -> CordisResult<()> {
        let mut registrations = Vec::new();
        for tool in self.workspace_tools.list() {
            let registration = self
                .agent_tools
                .register(Arc::new(AgentToolBridge::new(
                    Arc::clone(tool),
                    self.tool_context.clone(),
                )))
                .map_err(CordisError::custom)?;
            registrations.push(registration);
        }
        ctx.provide(Arc::clone(&self.workspace_tools));
        ctx.provide(self.agent_tools.clone());
        ctx.effect(move || {
            for registration in registrations {
                registration.unregister();
            }
        });
        Ok(())
    }
}

struct AgentToolBridge {
    tool: Arc<dyn WorkspaceTool>,
    context: ToolContext,
}

impl AgentToolBridge {
    fn new(tool: Arc<dyn WorkspaceTool>, context: ToolContext) -> Self {
        Self { tool, context }
    }

    fn needs_approval(name: &str) -> bool {
        matches!(
            name,
            "write_file"
                | "edit_file"
                | "create_directory"
                | "move_file"
                | "delete_file"
                | "run_command"
                | "write"
                | "edit"
                | "bash"
        )
    }
}

#[async_trait::async_trait]
impl novidia_agent::Tool for AgentToolBridge {
    fn name(&self) -> &str {
        self.tool.name()
    }

    fn description(&self) -> &str {
        self.tool.description()
    }

    fn parameters_schema(&self) -> serde_json::Value {
        self.tool.input_schema()
    }

    fn requires_approval(&self) -> bool {
        Self::needs_approval(self.tool.name())
    }

    async fn execute(
        &self,
        arguments: serde_json::Value,
        _context: novidia_agent::ToolContext,
    ) -> Result<novidia_agent::ToolOutput, novidia_agent::ToolError> {
        self.tool
            .call(arguments, &self.context)
            .await
            .map(|output| novidia_agent::ToolOutput::text(output.content))
            .map_err(|error| novidia_agent::ToolError::new(error.to_string()))
    }
}

pub struct PluginResolverImpl {
    llm: Arc<dyn LlmAdapter>,
    store: SessionStore,
    skills: SkillCatalog,
    tools: Arc<WorkspaceToolRegistry>,
    agent_tools: ToolRegistry,
    tool_context: ToolContext,
    profile: String,
}

impl PluginResolverImpl {
    pub fn new(
        llm: Arc<dyn LlmAdapter>,
        store: SessionStore,
        skills: SkillCatalog,
        tools: Arc<WorkspaceToolRegistry>,
        agent_tools: ToolRegistry,
        tool_context: ToolContext,
        profile: String,
    ) -> Self {
        Self {
            llm,
            store,
            skills,
            tools,
            agent_tools,
            tool_context,
            profile,
        }
    }
}

impl PluginResolver for PluginResolverImpl {
    fn resolve(&mut self, entry: &PluginEntry) -> CordisResult<Option<Box<dyn Plugin>>> {
        tracing::debug!(profile = %self.profile, plugin = %entry.name, "resolving runtime plugin");
        let plugin: Box<dyn Plugin> = match entry.name.as_str() {
            "llm" => Box::new(LlmPlugin::new(Arc::clone(&self.llm))),
            "session" => Box::new(SessionPlugin::new(self.store.clone())),
            "skill" => Box::new(SkillPlugin::new(self.skills.clone())),
            "tools" => Box::new(ToolsPlugin::new(
                Arc::clone(&self.tools),
                self.agent_tools.clone(),
                self.tool_context.clone(),
            )),
            _ => return Ok(None),
        };
        Ok(Some(plugin))
    }
}

pub fn default_entries(_profile: &str) -> Vec<PluginEntry> {
    vec![
        PluginEntry {
            id: Some("llm".to_owned()),
            name: "llm".to_owned(),
            provides: vec!["llm".to_owned()],
            ..PluginEntry::default()
        },
        PluginEntry {
            id: Some("session".to_owned()),
            name: "session".to_owned(),
            provides: vec!["session".to_owned()],
            ..PluginEntry::default()
        },
        PluginEntry {
            id: Some("tools".to_owned()),
            name: "tools".to_owned(),
            requires: vec!["session".to_owned()],
            provides: vec!["tools".to_owned()],
            ..PluginEntry::default()
        },
        PluginEntry {
            id: Some("skill".to_owned()),
            name: "skill".to_owned(),
            ..PluginEntry::default()
        },
    ]
}

pub fn default_workspace_path(home: &std::path::Path) -> PathBuf {
    home.join("workspace")
}
