//! Presets (named profiles) and the layered configuration composition.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use semver::Version;
use serde::{Deserialize, Serialize};

use crate::bundle::{Bundle, McpServer, SkillEntry};
use crate::error::{BootError, Result};

/// A configuration layer: a partial document merged over the previous one.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct PresetPatch {
    /// Settings contributed by the layer.
    #[serde(default)]
    pub settings: BTreeMap<String, serde_json::Value>,
    /// Plugin enablement contributed by the layer.
    #[serde(default)]
    pub plugins: BTreeMap<String, bool>,
    /// MCP servers contributed by the layer.
    #[serde(default)]
    pub mcp: BTreeMap<String, McpServer>,
    /// Skills contributed by the layer.
    #[serde(default)]
    pub skills: BTreeMap<String, SkillEntry>,
}

impl PresetPatch {
    /// Read a YAML patch document.
    pub fn load(path: impl AsRef<Path>) -> Result<Self> {
        let path = path.as_ref();
        let text = std::fs::read_to_string(path).map_err(|source| BootError::io(path, source))?;
        serde_yaml::from_str(&text)
            .map_err(|error| BootError::parse("yaml", path, error.to_string()))
    }

    /// Whether the layer carries no value at all.
    pub fn is_empty(&self) -> bool {
        self.settings.is_empty()
            && self.plugins.is_empty()
            && self.mcp.is_empty()
            && self.skills.is_empty()
    }
}

/// A named profile: settings, enabled plugins, MCP servers and skills.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Preset {
    /// Profile name.
    #[serde(default)]
    pub name: String,
    /// Settings of the profile.
    #[serde(default)]
    pub settings: BTreeMap<String, serde_json::Value>,
    /// Plugins enabled by the profile.
    #[serde(default)]
    pub plugins: BTreeMap<String, bool>,
    /// MCP servers of the profile.
    #[serde(default)]
    pub mcp: BTreeMap<String, McpServer>,
    /// Skills of the profile.
    #[serde(default)]
    pub skills: BTreeMap<String, SkillEntry>,
    /// Bundles the profile is built from, in load order.
    #[serde(default)]
    pub bundles: Vec<String>,
    /// Extra patch documents applied after the profile layer.
    #[serde(default)]
    pub patches: Vec<PathBuf>,
}

impl Preset {
    /// Read a YAML preset document.
    pub fn load(path: impl AsRef<Path>) -> Result<Self> {
        let path = path.as_ref();
        let text = std::fs::read_to_string(path).map_err(|source| BootError::io(path, source))?;
        serde_yaml::from_str(&text)
            .map_err(|error| BootError::parse("yaml", path, error.to_string()))
    }

    /// Read a named preset from the presets directory of a layout.
    pub fn load_named(layout: &crate::paths::Layout, name: &str) -> Result<Self> {
        let path = layout.preset(name);
        let mut preset = Preset::load(&path)?;
        if preset.name.is_empty() {
            preset.name = name.to_string();
        }
        Ok(preset)
    }

    /// Project the preset into a configuration layer.
    pub fn as_patch(&self) -> PresetPatch {
        PresetPatch {
            settings: self.settings.clone(),
            plugins: self.plugins.clone(),
            mcp: self.mcp.clone(),
            skills: self.skills.clone(),
        }
    }
}

/// One configuration layer of the boot composition.
#[derive(Debug, Clone)]
pub enum Layer {
    /// A bundle contributes its plugins, MCP servers, skills and settings.
    Bundle(Bundle),
    /// A named preset contributes its own document.
    Preset(Preset),
    /// An explicit patch document, identified by its origin.
    Patch {
        /// Human readable origin, usually a file path.
        origin: String,
        /// The decoded patch.
        patch: PresetPatch,
    },
}

impl Layer {
    /// Origin label used in diagnostics and in the boot plan.
    pub fn origin(&self) -> String {
        match self {
            Layer::Bundle(bundle) => format!("bundle:{}", bundle.name()),
            Layer::Preset(preset) => format!("preset:{}", preset.name),
            Layer::Patch { origin, .. } => origin.clone(),
        }
    }

    /// The patch carried by the layer.
    pub fn patch(&self) -> PresetPatch {
        match self {
            Layer::Bundle(bundle) => bundle.as_layer(),
            Layer::Preset(preset) => preset.as_patch(),
            Layer::Patch { patch, .. } => patch.clone(),
        }
    }
}

/// State of one plugin inside a composed profile.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PluginEntry {
    /// Whether the plugin is enabled.
    pub enabled: bool,
    /// Version declared by the bundle, when known.
    #[serde(default)]
    pub version: Option<Version>,
    /// Layer that introduced the plugin.
    #[serde(default)]
    pub source: String,
}

/// The composed result of the configuration layers.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ProfileState {
    /// Merged settings.
    #[serde(default)]
    pub settings: BTreeMap<String, serde_json::Value>,
    /// Plugins, keyed by name.
    #[serde(default)]
    pub plugins: BTreeMap<String, PluginEntry>,
    /// MCP servers, keyed by name.
    #[serde(default)]
    pub mcp: BTreeMap<String, McpServer>,
    /// Skills, keyed by name.
    #[serde(default)]
    pub skills: BTreeMap<String, SkillEntry>,
    /// Order in which the plugins were introduced.
    #[serde(default)]
    pub plugin_order: Vec<String>,
    /// Origins of the applied layers, in application order.
    #[serde(default)]
    pub layers: Vec<String>,
}

impl ProfileState {
    /// Compose the layers in order; later layers win.
    pub fn compose(layers: &[Layer]) -> Result<Self> {
        let mut state = ProfileState::default();
        for layer in layers {
            state.apply(layer);
        }
        Ok(state)
    }

    /// Apply one layer over the current state.
    pub fn apply(&mut self, layer: &Layer) {
        let origin = layer.origin();
        let patch = layer.patch();
        for (key, value) in patch.settings {
            let merged = match self.settings.get(&key) {
                Some(existing) => merge_value(existing, &value),
                None => value,
            };
            self.settings.insert(key, merged);
        }
        for (name, enabled) in patch.plugins {
            self.set_plugin(name, enabled, &origin);
        }
        for (name, server) in patch.mcp {
            self.mcp.insert(name, server);
        }
        for (name, skill) in patch.skills {
            self.skills.insert(name, skill);
        }
        self.layers.push(origin);
    }

    /// Enable or disable a plugin, keeping the introduction order stable.
    pub fn set_plugin(&mut self, name: impl Into<String>, enabled: bool, source: &str) {
        let name = name.into();
        match self.plugins.get_mut(&name) {
            Some(entry) => {
                entry.enabled = enabled;
                if source.starts_with("bundle:") {
                    entry.source = source.to_string();
                }
            }
            None => {
                self.plugins.insert(
                    name.clone(),
                    PluginEntry {
                        enabled,
                        version: None,
                        source: source.to_string(),
                    },
                );
                self.plugin_order.push(name);
            }
        }
    }

    /// Plugins that are enabled, in introduction order.
    pub fn enabled_plugins(&self) -> Vec<&str> {
        self.plugin_order
            .iter()
            .filter(|name| {
                self.plugins
                    .get(*name)
                    .map(|entry| entry.enabled)
                    .unwrap_or(false)
            })
            .map(String::as_str)
            .collect()
    }
}

/// Merge two JSON values; objects merge recursively, everything else is replaced.
pub fn merge_value(base: &serde_json::Value, overlay: &serde_json::Value) -> serde_json::Value {
    match (base, overlay) {
        (serde_json::Value::Object(base), serde_json::Value::Object(overlay)) => {
            let mut merged = base.clone();
            for (key, value) in overlay {
                let next = match merged.get(key) {
                    Some(existing) => merge_value(existing, value),
                    None => value.clone(),
                };
                merged.insert(key.clone(), next);
            }
            serde_json::Value::Object(merged)
        }
        (_, overlay) => overlay.clone(),
    }
}
