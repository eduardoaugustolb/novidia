use std::path::PathBuf;

/// Errors produced by the boot services.
#[derive(Debug, thiserror::Error)]
pub enum BootError {
    /// A file could not be read or written.
    #[error("io error at {path}: {source}")]
    Io {
        /// The path involved in the failure.
        path: PathBuf,
        /// The underlying I/O failure.
        #[source]
        source: std::io::Error,
    },

    /// A document could not be decoded.
    #[error("invalid {kind} at {path}: {reason}")]
    Parse {
        /// The kind of document (`yaml`, `json`, ...).
        kind: &'static str,
        /// The path of the offending document.
        path: PathBuf,
        /// Why the document was rejected.
        reason: String,
    },

    /// A content hash did not match the manifest.
    #[error("integrity check failed at {path}: expected sha256 {expected}, got {actual}")]
    Integrity {
        /// The path whose content was checked.
        path: PathBuf,
        /// The hash declared by the manifest.
        expected: String,
        /// The hash computed from the content.
        actual: String,
    },

    /// A semantic version could not be parsed.
    #[error("invalid version {value:?}: {reason}")]
    Version {
        /// The rejected version text.
        value: String,
        /// Why it was rejected.
        reason: String,
    },

    /// The command line could not be parsed.
    #[error("{0}")]
    Cmdline(String),

    /// The requested plugin is not installed.
    #[error("plugin {0:?} is not installed")]
    PluginNotInstalled(String),

    /// The plugin is already installed.
    #[error("plugin {0:?} is already installed")]
    PluginAlreadyInstalled(String),

    /// The plugin is already enabled.
    #[error("plugin {0:?} is already enabled")]
    PluginAlreadyEnabled(String),

    /// The plugin is already disabled.
    #[error("plugin {0:?} is already disabled")]
    PluginAlreadyDisabled(String),

    /// The market does not know the requested entry.
    #[error("market entry {0:?} was not found")]
    MarketEntryNotFound(String),

    /// A bundle does not declare the requested plugin.
    #[error("bundle {bundle:?} does not declare plugin {plugin:?}")]
    PluginNotInBundle {
        /// The bundle name.
        bundle: String,
        /// The requested plugin name.
        plugin: String,
    },

    /// The effect sink refused to apply the effects of a plugin.
    #[error("effect sink failed for plugin {plugin:?}: {reason}")]
    Effect {
        /// The plugin whose effects failed.
        plugin: String,
        /// The reason reported by the sink.
        reason: String,
    },
}

impl BootError {
    /// Build an I/O error carrying the path that failed.
    pub fn io(path: impl Into<PathBuf>, source: std::io::Error) -> Self {
        BootError::Io {
            path: path.into(),
            source,
        }
    }

    /// Build a parse error carrying the path that failed.
    pub fn parse(kind: &'static str, path: impl Into<PathBuf>, reason: impl Into<String>) -> Self {
        BootError::Parse {
            kind,
            path: path.into(),
            reason: reason.into(),
        }
    }
}

/// Result alias used across the crate.
pub type Result<T> = std::result::Result<T, BootError>;
