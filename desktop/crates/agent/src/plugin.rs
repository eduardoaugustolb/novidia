//! Plugin-facing hook that lets plugins register tools on the runtime.
//!
//! `novidia-cordis` is still under construction, so this crate owns the
//! registration surface. The cordis runtime is expected to expose the same
//! shape through its `SetupContext` (see the crate report for the exact
//! signatures): a `ToolSetupContext` created from the runtime setup, where
//! `register_tool` records a reversible effect.

use std::sync::Arc;

use thiserror::Error;

use crate::registry::{Registration, ToolRegistry, ToolRegistryError};
use crate::tool::Tool;

/// Errors raised while setting up a tool plugin.
#[derive(Debug, Error)]
pub enum ToolPluginError {
    #[error("tool registration failed: {0}")]
    Registry(#[from] ToolRegistryError),
}

/// Setup surface handed to a plugin that contributes tools.
///
/// Every registration is reversible: dropping the setup context (or the
/// returned handle) unregisters the tools, mirroring `ctx.effect()` in the
/// plugin runtime.
pub struct ToolSetupContext<'a> {
    registry: &'a ToolRegistry,
    registrations: Vec<Registration>,
    effects: Vec<Box<dyn FnOnce() + Send + 'static>>,
}

impl std::fmt::Debug for ToolSetupContext<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ToolSetupContext")
            .field("registrations", &self.registrations.len())
            .field("effects", &self.effects.len())
            .finish()
    }
}

impl<'a> ToolSetupContext<'a> {
    pub fn new(registry: &'a ToolRegistry) -> Self {
        Self {
            registry,
            registrations: Vec::new(),
            effects: Vec::new(),
        }
    }

    /// Registry the plugin contributes to.
    pub fn registry(&self) -> &ToolRegistry {
        self.registry
    }

    /// Registers a tool and remembers how to remove it.
    pub fn register_tool(&mut self, tool: Arc<dyn Tool>) -> Result<(), ToolPluginError> {
        let registration = self.registry.register(tool)?;
        self.registrations.push(registration);
        Ok(())
    }

    /// Registers a reversible effect, mirroring `ctx.effect()`.
    pub fn effect(&mut self, dispose: impl FnOnce() + Send + 'static) {
        self.effects.push(Box::new(dispose));
    }
}

/// Plugin that contributes tools to the runtime.
pub trait ToolPlugin: Send + Sync {
    /// Plugin name, used in diagnostics.
    fn name(&self) -> &str;

    /// Registers the plugin tools and effects.
    fn setup(&self, ctx: &mut ToolSetupContext<'_>) -> Result<(), ToolPluginError>;
}

/// Handle of an installed plugin; dropping it unwinds the plugin effects.
pub struct ToolPluginHandle {
    name: String,
    registrations: Vec<Registration>,
    effects: Vec<Box<dyn FnOnce() + Send + 'static>>,
}

impl std::fmt::Debug for ToolPluginHandle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ToolPluginHandle")
            .field("name", &self.name)
            .field("registrations", &self.registrations.len())
            .field("effects", &self.effects.len())
            .finish()
    }
}

impl ToolPluginHandle {
    pub fn name(&self) -> &str {
        &self.name
    }
}

impl Drop for ToolPluginHandle {
    fn drop(&mut self) {
        for effect in self.effects.drain(..) {
            effect();
        }
        for registration in self.registrations.drain(..) {
            registration.unregister();
        }
    }
}

/// Installs a plugin into a registry and returns the reversible handle.
pub fn install_tool_plugin(
    registry: &ToolRegistry,
    plugin: &dyn ToolPlugin,
) -> Result<ToolPluginHandle, ToolPluginError> {
    let mut ctx = ToolSetupContext::new(registry);
    plugin.setup(&mut ctx)?;
    Ok(ToolPluginHandle {
        name: plugin.name().to_owned(),
        registrations: ctx.registrations,
        effects: ctx.effects,
    })
}
