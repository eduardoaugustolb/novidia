//! Plugin manager: installation, enablement and removal of local plugins.
//!
//! Enabling a plugin produces *effects* on the running harness (services,
//! MCP servers, skills, settings). The manager never applies them itself: it
//! hands an [`EffectRequest`] to an [`EffectSink`] owned by the host and keeps
//! the returned [`Disposer`] so disabling the plugin undoes exactly what was
//! applied.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use semver::Version;
use serde::{Deserialize, Serialize};

use crate::bundle::{Bundle, McpServer, SkillEntry};
use crate::error::{BootError, Result};

/// File name of the plugin state inside a profile directory.
pub const STATE_FILE: &str = "plugins.json";

/// Directory holding the installed plugin contents.
pub const PLUGINS_DIR: &str = "plugins";

/// An installed plugin.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InstalledPlugin {
    /// Plugin package name.
    pub name: String,
    /// Installed version.
    pub version: Version,
    /// Bundle the plugin was installed from.
    #[serde(default)]
    pub bundle: String,
    /// Directory holding the plugin content.
    #[serde(default)]
    pub path: Option<PathBuf>,
    /// Digest of the installed content.
    #[serde(default)]
    pub sha256: Option<String>,
    /// Services provided by the plugin.
    #[serde(default)]
    pub provides: Vec<String>,
    /// MCP servers contributed by the plugin.
    #[serde(default)]
    pub mcp: Vec<McpServer>,
    /// Skills contributed by the plugin.
    #[serde(default)]
    pub skills: Vec<SkillEntry>,
    /// Whether the plugin is enabled.
    #[serde(default)]
    pub enabled: bool,
}

/// The persisted state of a profile's plugins.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PluginState {
    /// Installed plugins, keyed by name.
    #[serde(default)]
    pub plugins: BTreeMap<String, InstalledPlugin>,
}

/// The effects a plugin installs when it is enabled.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EffectRequest {
    /// Plugin being enabled.
    pub plugin: String,
    /// Version of the plugin.
    pub version: Version,
    /// Services the plugin provides.
    #[serde(default)]
    pub services: Vec<String>,
    /// MCP servers the plugin contributes.
    #[serde(default)]
    pub mcp_servers: Vec<McpServer>,
    /// Skills the plugin contributes.
    #[serde(default)]
    pub skills: Vec<SkillEntry>,
    /// Settings the plugin contributes.
    #[serde(default)]
    pub settings: BTreeMap<String, serde_json::Value>,
}

/// An undo handle returned by an [`EffectSink`].
///
/// `dispose` must be called exactly once and must restore the state the
/// harness had before the plugin was enabled.
pub trait Disposer: Send {
    /// Undo the applied effects.
    fn dispose(self: Box<Self>);
}

/// A disposer that does nothing, used when an effect needs no rollback.
pub struct NoopDisposer;

impl Disposer for NoopDisposer {
    fn dispose(self: Box<Self>) {}
}

/// Failure reported by an [`EffectSink`].
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{reason}")]
pub struct EffectError {
    /// Plugin whose effects failed.
    pub plugin: String,
    /// Why they failed.
    pub reason: String,
}

impl EffectError {
    /// Build an effect error.
    pub fn new(plugin: impl Into<String>, reason: impl Into<String>) -> Self {
        EffectError {
            plugin: plugin.into(),
            reason: reason.into(),
        }
    }
}

/// Applies plugin effects to the running harness.
///
/// The host implements this trait against its own plugin system (for gpUI,
/// against the `cordis` crate): the trait deliberately exposes no runtime
/// types, so `novidia-boot` stays independent of the container.
pub trait EffectSink: Send {
    /// Apply the effects of a plugin.
    ///
    /// The returned disposer is stored by the manager and called when the
    /// plugin is disabled or removed. Returning an error must leave the
    /// harness unchanged.
    fn apply(
        &mut self,
        request: &EffectRequest,
    ) -> std::result::Result<Box<dyn Disposer>, EffectError>;
}

/// An [`EffectSink`] that records what it was asked to do.
///
/// Useful for tests and for hosts that apply effects elsewhere.
#[derive(Debug, Default)]
pub struct RecordingSink {
    /// Requests applied so far, in application order.
    pub applied: Vec<EffectRequest>,
    disposed: Arc<Mutex<Vec<String>>>,
    /// When set, applying a plugin fails with this reason.
    pub failure: Option<String>,
}

impl RecordingSink {
    /// Build an empty sink.
    pub fn new() -> Self {
        RecordingSink::default()
    }

    /// The plugins whose effects were disposed, in disposal order.
    pub fn disposals(&self) -> Vec<String> {
        self.disposed
            .lock()
            .map(|value| value.clone())
            .unwrap_or_default()
    }
}

impl EffectSink for RecordingSink {
    fn apply(
        &mut self,
        request: &EffectRequest,
    ) -> std::result::Result<Box<dyn Disposer>, EffectError> {
        if let Some(reason) = &self.failure {
            return Err(EffectError::new(request.plugin.clone(), reason.clone()));
        }
        self.applied.push(request.clone());
        let name = request.plugin.clone();
        Ok(Box::new(RecordingDisposer {
            name,
            sink: self.disposed.clone(),
        }))
    }
}

struct RecordingDisposer {
    name: String,
    sink: Arc<Mutex<Vec<String>>>,
}

impl Disposer for RecordingDisposer {
    fn dispose(self: Box<Self>) {
        if let Ok(mut sink) = self.sink.lock() {
            sink.push(self.name.clone());
        }
    }
}

/// Manager of the plugins of one profile.
pub struct PluginManager {
    root: PathBuf,
    state_path: PathBuf,
    state: PluginState,
    disposers: BTreeMap<String, Box<dyn Disposer>>,
}

impl PluginManager {
    /// Open the manager of a profile directory, loading the persisted state.
    pub async fn open(root: impl AsRef<Path>) -> Result<Self> {
        let root = root.as_ref().to_path_buf();
        let state_path = root.join(STATE_FILE);
        let state = match tokio::fs::read_to_string(&state_path).await {
            Ok(text) => serde_json::from_str(&text)
                .map_err(|error| BootError::parse("json", &state_path, error.to_string()))?,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => PluginState::default(),
            Err(error) => return Err(BootError::io(&state_path, error)),
        };
        Ok(PluginManager {
            root,
            state_path,
            state,
            disposers: BTreeMap::new(),
        })
    }

    /// Build a manager over an explicit state file.
    pub async fn open_with_state(state_path: impl AsRef<Path>) -> Result<Self> {
        let state_path = state_path.as_ref().to_path_buf();
        let root = state_path
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| PathBuf::from("."));
        let state = match tokio::fs::read_to_string(&state_path).await {
            Ok(text) => serde_json::from_str(&text)
                .map_err(|error| BootError::parse("json", &state_path, error.to_string()))?,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => PluginState::default(),
            Err(error) => return Err(BootError::io(&state_path, error)),
        };
        Ok(PluginManager {
            root,
            state_path,
            state,
            disposers: BTreeMap::new(),
        })
    }

    /// The profile directory managed by this manager.
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// The persisted state.
    pub fn state(&self) -> &PluginState {
        &self.state
    }

    /// Installed plugins, ordered by name.
    pub fn installed(&self) -> Vec<&InstalledPlugin> {
        self.state.plugins.values().collect()
    }

    /// Look up an installed plugin.
    pub fn plugin(&self, name: &str) -> Option<&InstalledPlugin> {
        self.state.plugins.get(name)
    }

    /// Install one plugin declared by a bundle.
    ///
    /// The bundle content is copied into the profile's plugin directory and
    /// its hash is verified before the plugin is recorded.
    pub async fn install_from_bundle(
        &mut self,
        bundle: &Bundle,
        plugin: &str,
    ) -> Result<InstalledPlugin> {
        let declaration = bundle
            .plugin(plugin)
            .ok_or_else(|| BootError::PluginNotInBundle {
                bundle: bundle.name().to_string(),
                plugin: plugin.to_string(),
            })?;
        if self.state.plugins.contains_key(plugin) {
            return Err(BootError::PluginAlreadyInstalled(plugin.to_string()));
        }
        bundle.verify()?;

        let mut installed = InstalledPlugin {
            name: declaration.name.clone(),
            version: declaration
                .version
                .clone()
                .unwrap_or_else(|| Version::new(0, 0, 0)),
            bundle: bundle.name().to_string(),
            path: None,
            sha256: None,
            provides: declaration.provides.clone(),
            mcp: declaration.mcp.clone(),
            skills: declaration.skills.clone(),
            enabled: false,
        };

        if let Some(relative) = &declaration.path {
            let source = bundle.resolve(relative)?;
            let digest = crate::bundle::hash_path(&source)?;
            if let Some(expected) = &declaration.sha256 {
                crate::bundle::verify_hash(&source, expected)?;
            }
            let target = self.root.join(PLUGINS_DIR).join(sanitize(plugin));
            copy_dir(&source, &target).await?;
            installed.path = Some(target);
            installed.sha256 = Some(digest);
        }

        self.state
            .plugins
            .insert(plugin.to_string(), installed.clone());
        self.persist().await?;
        Ok(installed)
    }

    /// Enable an installed plugin, applying its effects through `sink`.
    pub async fn enable(&mut self, name: &str, sink: &mut dyn EffectSink) -> Result<()> {
        let plugin = self
            .state
            .plugins
            .get(name)
            .ok_or_else(|| BootError::PluginNotInstalled(name.to_string()))?
            .clone();
        if plugin.enabled {
            return Err(BootError::PluginAlreadyEnabled(name.to_string()));
        }
        let request = EffectRequest {
            plugin: plugin.name.clone(),
            version: plugin.version.clone(),
            services: plugin.provides.clone(),
            mcp_servers: plugin.mcp.clone(),
            skills: plugin.skills.clone(),
            settings: BTreeMap::new(),
        };
        let disposer = sink.apply(&request).map_err(|error| BootError::Effect {
            plugin: error.plugin,
            reason: error.reason,
        })?;
        self.disposers.insert(name.to_string(), disposer);
        if let Some(entry) = self.state.plugins.get_mut(name) {
            entry.enabled = true;
        }
        self.persist().await?;
        Ok(())
    }

    /// Disable an enabled plugin, undoing its effects.
    pub async fn disable(&mut self, name: &str) -> Result<()> {
        let plugin = self
            .state
            .plugins
            .get(name)
            .ok_or_else(|| BootError::PluginNotInstalled(name.to_string()))?
            .clone();
        if !plugin.enabled {
            return Err(BootError::PluginAlreadyDisabled(name.to_string()));
        }
        if let Some(disposer) = self.disposers.remove(name) {
            disposer.dispose();
        }
        if let Some(entry) = self.state.plugins.get_mut(name) {
            entry.enabled = false;
        }
        self.persist().await?;
        Ok(())
    }

    /// Remove an installed plugin, disabling it first when needed.
    pub async fn remove(&mut self, name: &str) -> Result<()> {
        let plugin = self
            .state
            .plugins
            .get(name)
            .ok_or_else(|| BootError::PluginNotInstalled(name.to_string()))?
            .clone();
        if plugin.enabled {
            self.disable(name).await?;
        }
        if let Some(path) = &plugin.path
            && path.exists()
        {
            tokio::fs::remove_dir_all(path)
                .await
                .map_err(|source| BootError::io(path, source))?;
        }
        self.state.plugins.remove(name);
        self.persist().await?;
        Ok(())
    }

    /// Write the state to disk.
    pub async fn persist(&self) -> Result<()> {
        if let Some(parent) = self.state_path.parent() {
            tokio::fs::create_dir_all(parent)
                .await
                .map_err(|source| BootError::io(parent, source))?;
        }
        let text = serde_json::to_string_pretty(&self.state)
            .map_err(|error| BootError::parse("json", &self.state_path, error.to_string()))?;
        tokio::fs::write(&self.state_path, text)
            .await
            .map_err(|source| BootError::io(&self.state_path, source))
    }
}

/// Turn a plugin name into a safe directory name.
pub fn sanitize(name: &str) -> String {
    name.chars()
        .map(|character| {
            if character.is_ascii_alphanumeric() || character == '.' || character == '-' {
                character
            } else {
                '_'
            }
        })
        .collect()
}

async fn copy_dir(source: &Path, target: &Path) -> Result<()> {
    copy_tree(source, target)
}

fn copy_tree(source: &Path, target: &Path) -> Result<()> {
    let metadata = std::fs::metadata(source).map_err(|error| BootError::io(source, error))?;
    if metadata.is_file() {
        if let Some(parent) = target.parent() {
            std::fs::create_dir_all(parent).map_err(|error| BootError::io(parent, error))?;
        }
        std::fs::copy(source, target).map_err(|error| BootError::io(source, error))?;
        return Ok(());
    }
    std::fs::create_dir_all(target).map_err(|error| BootError::io(target, error))?;
    let entries = std::fs::read_dir(source).map_err(|error| BootError::io(source, error))?;
    for entry in entries {
        let entry = entry.map_err(|error| BootError::io(source, error))?;
        let child_target = target.join(entry.file_name());
        copy_tree(&entry.path(), &child_target)?;
    }
    Ok(())
}
