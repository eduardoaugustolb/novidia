//! Error types shared by the Cordis runtime.

/// Boxed error used by plugin implementations that fail with their own error type.
pub type BoxError = Box<dyn std::error::Error + Send + Sync + 'static>;

/// Result alias used across the crate.
pub type Result<T> = std::result::Result<T, CordisError>;

/// Errors produced by the plugin runtime and by the YAML composition loader.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum CordisError {
    /// A plugin failed while running its `setup` callback.
    #[error("plugin `{plugin}` failed to start: {source}")]
    PluginSetup {
        /// Name reported by the plugin.
        plugin: String,
        /// Original failure raised by the plugin.
        #[source]
        source: BoxError,
    },

    /// Two plugins with the same name are registered in the same registry.
    #[error("a plugin named `{0}` is already loaded")]
    DuplicatePlugin(String),

    /// The requested plugin is not part of the registry.
    #[error("plugin `{0}` is not loaded")]
    PluginNotFound(String),

    /// A profile references a bundle that was not supplied to the resolver.
    #[error("unknown bundle `{0}`")]
    UnknownBundle(String),

    /// A patch addresses an entry id that does not exist in the current rows.
    #[error("patch targets unknown entry `{0}`")]
    UnknownPatchTarget(String),

    /// A patch asserts a plugin name that differs from the targeted row.
    #[error("patch for entry `{id}` asserts plugin `{expected}` but the row is `{actual}`")]
    PatchNameMismatch {
        /// Target entry id.
        id: String,
        /// Plugin name asserted by the patch.
        expected: String,
        /// Plugin name declared by the targeted row.
        actual: String,
    },

    /// A row requires an entry that is not part of the composition.
    #[error("entry `{id}` requires `{dependency}`, which is not part of the composition")]
    MissingDependency {
        /// Id of the row declaring the requirement.
        id: String,
        /// Missing dependency id.
        dependency: String,
    },

    /// The dependency graph of the composition contains a cycle.
    #[error("dependency cycle between entries: {0}")]
    DependencyCycle(String),

    /// The YAML document does not describe a valid patch or composition.
    #[error("invalid composition: {0}")]
    InvalidComposition(String),

    /// Arbitrary error raised by a plugin implementation.
    #[error("plugin error: {0}")]
    Custom(#[source] BoxError),

    /// A listener panicked while handling an event.
    #[error("a listener of event `{event}` panicked")]
    ListenerPanicked {
        /// Name of the event whose listener panicked.
        event: &'static str,
    },

    /// YAML parsing failure.
    #[error("invalid yaml: {0}")]
    Yaml(#[from] serde_yaml::Error),

    /// Filesystem failure while reading a patch or bundle file.
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
}

impl CordisError {
    /// Wraps an arbitrary error as a plugin error.
    pub fn custom(error: impl Into<BoxError>) -> Self {
        Self::Custom(error.into())
    }
}
