//! Plugin contract and plugin resolution.

use crate::composition::PluginEntry;
use crate::error::{CordisError, Result};
use crate::registry::SetupContext;

/// A plugin contributes services, effects and event listeners to a registry.
///
/// Every registration performed during [`Plugin::setup`] belongs to the
/// plugin: unloading it removes the services and listeners it published and
/// runs the effects it registered in reverse order.
pub trait Plugin: Send + Sync + 'static {
    /// Name identifying the plugin inside a registry.
    fn name(&self) -> &str;

    /// Runs the plugin body, registering its contributions in `ctx`.
    fn setup(&self, ctx: &mut SetupContext) -> Result<()>;
}

/// Resolves composition rows into concrete plugin instances.
///
/// Implementations map the plugin `name` declared in YAML to the code that
/// implements it, and may use `entry.config` to configure the instance.
pub trait PluginResolver {
    /// Resolves a row, returning `None` when the plugin does not apply to the
    /// current host (for example an unsupported platform).
    fn resolve(&mut self, entry: &PluginEntry) -> Result<Option<Box<dyn Plugin>>>;
}

/// Failure recorded while loading one plugin of a composition.
#[derive(Debug, thiserror::Error)]
#[error("plugin `{name}` failed to load: {source}")]
pub struct PluginFailure {
    /// Name of the plugin that failed.
    pub name: String,
    /// Underlying error.
    #[source]
    pub source: CordisError,
}

/// Outcome of loading a whole composition.
///
/// A failing plugin does not abort the composition: the remaining plugins are
/// still loaded and the failures are reported to the caller.
#[derive(Debug, Default)]
pub struct LoadReport {
    /// Names of the plugins that were loaded successfully, in load order.
    pub loaded: Vec<String>,
    /// Plugins that failed to load, in load order.
    pub failures: Vec<PluginFailure>,
}

impl LoadReport {
    /// Reports whether every plugin of the composition loaded successfully.
    pub fn is_complete(&self) -> bool {
        self.failures.is_empty()
    }
}
