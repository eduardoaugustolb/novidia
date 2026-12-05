//! Registry of tools owned by the agent runtime.

use std::sync::{Arc, RwLock};

use serde_json::Value;
use thiserror::Error;

use crate::provider::ToolSchema;
use crate::tool::{Tool, ToolContext, ToolError, ToolOutput};

/// Errors raised by the registry.
#[derive(Debug, Error)]
pub enum ToolRegistryError {
    #[error("tool \"{0}\" is already registered")]
    DuplicateName(String),
    #[error("tool registry lock poisoned")]
    Poisoned,
}

/// Handle returned by a registration.
///
/// The tool stays registered until [`Registration::unregister`] is called or
/// the owning plugin is unloaded (the plugin handle removes every tool it
/// registered). Dropping the handle alone does not unregister the tool.
#[derive(Debug)]
pub struct Registration {
    name: String,
    registry: Arc<ToolRegistryInner>,
}

impl Registration {
    /// Name of the registered tool.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Removes the tool from the registry. Returns whether it was present.
    pub fn unregister(&self) -> bool {
        self.registry.remove(&self.name)
    }
}

#[derive(Default)]
struct ToolRegistryInner {
    /// Entries in registration order.
    tools: RwLock<Vec<(String, Arc<dyn Tool>)>>,
}

impl std::fmt::Debug for ToolRegistryInner {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let names: Vec<String> = self
            .tools
            .read()
            .map(|tools| tools.iter().map(|(name, _)| name.clone()).collect())
            .unwrap_or_default();
        f.debug_struct("ToolRegistryInner")
            .field("tools", &names)
            .finish()
    }
}

impl ToolRegistryInner {
    fn remove(&self, name: &str) -> bool {
        match self.tools.write() {
            Ok(mut tools) => {
                let before = tools.len();
                tools.retain(|(registered, _)| registered != name);
                before != tools.len()
            }
            Err(_) => false,
        }
    }
}

/// Registry of tools keyed by name.
///
/// Registration order is preserved for the model-facing tool list.
#[derive(Debug, Clone, Default)]
pub struct ToolRegistry {
    inner: Arc<ToolRegistryInner>,
}

impl ToolRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    /// Registers a tool. Fails when the name is already taken.
    pub fn register(&self, tool: Arc<dyn Tool>) -> Result<Registration, ToolRegistryError> {
        let name = tool.name().to_owned();
        let mut tools = self
            .inner
            .tools
            .write()
            .map_err(|_| ToolRegistryError::Poisoned)?;
        if tools.iter().any(|(registered, _)| registered == &name) {
            return Err(ToolRegistryError::DuplicateName(name));
        }
        tools.push((name.clone(), tool));
        Ok(Registration {
            name,
            registry: Arc::clone(&self.inner),
        })
    }

    /// Removes a tool by name. Returns whether a tool was removed.
    pub fn unregister(&self, name: &str) -> bool {
        self.inner.remove(name)
    }

    /// Looks up one tool.
    pub fn get(&self, name: &str) -> Option<Arc<dyn Tool>> {
        self.inner.tools.read().ok().and_then(|tools| {
            tools
                .iter()
                .find(|(registered, _)| registered == name)
                .map(|(_, tool)| Arc::clone(tool))
        })
    }

    /// Lists every registered tool in registration order.
    pub fn list(&self) -> Vec<Arc<dyn Tool>> {
        let Ok(tools) = self.inner.tools.read() else {
            return Vec::new();
        };
        tools.iter().map(|(_, tool)| Arc::clone(tool)).collect()
    }

    /// Model-facing declarations of every registered tool.
    pub fn schemas(&self) -> Vec<ToolSchema> {
        self.list()
            .into_iter()
            .map(|tool| ToolSchema {
                name: tool.name().to_owned(),
                description: tool.description().to_owned(),
                parameters: tool.parameters_schema(),
            })
            .collect()
    }

    /// Number of registered tools.
    pub fn len(&self) -> usize {
        self.inner
            .tools
            .read()
            .map(|tools| tools.len())
            .unwrap_or(0)
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

/// Async handler of a function tool.
type ToolHandler = Box<
    dyn Fn(Value, ToolContext) -> futures::future::BoxFuture<'static, Result<ToolOutput, ToolError>>
        + Send
        + Sync,
>;

/// Convenience helper for tools declared as a plain function.
pub struct FunctionTool {
    name: String,
    description: String,
    schema: Value,
    requires_approval: bool,
    handler: ToolHandler,
}

impl std::fmt::Debug for FunctionTool {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FunctionTool")
            .field("name", &self.name)
            .field("description", &self.description)
            .field("requires_approval", &self.requires_approval)
            .finish()
    }
}

impl FunctionTool {
    pub fn new<F, Fut>(
        name: impl Into<String>,
        description: impl Into<String>,
        schema: Value,
        requires_approval: bool,
        handler: F,
    ) -> Self
    where
        F: Fn(Value, ToolContext) -> Fut + Send + Sync + 'static,
        Fut: futures::Future<Output = Result<ToolOutput, ToolError>> + Send + 'static,
    {
        Self {
            name: name.into(),
            description: description.into(),
            schema,
            requires_approval,
            handler: Box::new(move |args, context| Box::pin(handler(args, context))),
        }
    }
}

#[async_trait::async_trait]
impl Tool for FunctionTool {
    fn name(&self) -> &str {
        &self.name
    }

    fn description(&self) -> &str {
        &self.description
    }

    fn parameters_schema(&self) -> Value {
        self.schema.clone()
    }

    fn requires_approval(&self) -> bool {
        self.requires_approval
    }

    async fn execute(
        &self,
        arguments: Value,
        context: ToolContext,
    ) -> Result<ToolOutput, ToolError> {
        (self.handler)(arguments, context).await
    }
}
