//! The boot plan: the deterministic result of composing the configuration
//! layers of a profile.

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

use semver::Version;
use serde::{Deserialize, Serialize};

use crate::bundle::{Bundle, McpServer, SkillEntry};
use crate::error::{BootError, Result};
use crate::paths::Layout;
use crate::preset::{Layer, Preset, PresetPatch, ProfileState};

/// Severity of a boot diagnostic.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DiagnosticSeverity {
    /// Informational message.
    Info,
    /// Something that may change the behaviour of the harness.
    Warning,
    /// Something that prevents the requested configuration.
    Error,
}

/// One diagnostic emitted while building the plan.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Diagnostic {
    /// Severity of the diagnostic.
    pub severity: DiagnosticSeverity,
    /// Stable machine readable code.
    pub code: String,
    /// Human readable message.
    pub message: String,
}

impl Diagnostic {
    /// Build a diagnostic.
    pub fn new(
        severity: DiagnosticSeverity,
        code: impl Into<String>,
        message: impl Into<String>,
    ) -> Self {
        Diagnostic {
            severity,
            code: code.into(),
            message: message.into(),
        }
    }
}

/// The kind of a configuration layer applied by the plan.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum PatchKind {
    /// A bundle layer.
    Bundle,
    /// The profile's own preset.
    Profile,
    /// A patch document of the profile.
    ProfilePatch,
    /// The user wide patch document.
    HomePatch,
    /// A patch document requested with `--patch`.
    Overlay,
    /// The installed plugin state of the profile.
    PluginState,
}

/// One applied configuration layer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppliedPatch {
    /// Kind of the layer.
    pub kind: PatchKind,
    /// Origin of the layer: a bundle name or a file path.
    pub origin: String,
}

/// One plugin of the boot plan.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PluginPlan {
    /// Plugin name.
    pub name: String,
    /// Version declared by the bundle, when known.
    #[serde(default)]
    pub version: Option<Version>,
    /// Whether the plugin is enabled.
    pub enabled: bool,
    /// Layer that introduced the plugin.
    pub source: String,
}

/// The deterministic output of the boot composition.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BootPlan {
    /// Profile the plan belongs to.
    pub profile: String,
    /// Plugins to load, in load order.
    pub plugins: Vec<PluginPlan>,
    /// Configuration layers applied, in application order.
    pub patches: Vec<AppliedPatch>,
    /// Merged settings.
    pub settings: BTreeMap<String, serde_json::Value>,
    /// MCP servers of the profile.
    pub mcp_servers: BTreeMap<String, McpServer>,
    /// Skills of the profile.
    pub skills: BTreeMap<String, SkillEntry>,
    /// Diagnostics collected while building the plan.
    pub diagnostics: Vec<Diagnostic>,
}

impl BootPlan {
    /// The enabled plugins, in load order.
    pub fn enabled_plugins(&self) -> Vec<&str> {
        self.plugins
            .iter()
            .filter(|plugin| plugin.enabled)
            .map(|plugin| plugin.name.as_str())
            .collect()
    }

    /// The diagnostics with the given severity.
    pub fn diagnostics_of(&self, severity: DiagnosticSeverity) -> Vec<&Diagnostic> {
        self.diagnostics
            .iter()
            .filter(|diagnostic| diagnostic.severity == severity)
            .collect()
    }
}

/// Builder of a boot plan.
#[derive(Debug, Clone)]
pub struct BootBuilder {
    layout: Layout,
    profile: String,
    bundles: Vec<Bundle>,
    preset: Option<Preset>,
    overlays: Vec<PathBuf>,
}

impl BootBuilder {
    /// Build a plan for `profile` under `layout`.
    pub fn new(layout: Layout, profile: impl Into<String>) -> Self {
        BootBuilder {
            layout,
            profile: profile.into(),
            bundles: Vec::new(),
            preset: None,
            overlays: Vec::new(),
        }
    }

    /// Add a bundle layer; bundles are applied in the order they are added.
    pub fn bundle(mut self, bundle: Bundle) -> Self {
        self.bundles.push(bundle);
        self
    }

    /// Add several bundle layers.
    pub fn bundles(mut self, bundles: impl IntoIterator<Item = Bundle>) -> Self {
        self.bundles.extend(bundles);
        self
    }

    /// Set the profile preset used as the profile layer.
    pub fn preset(mut self, preset: Preset) -> Self {
        self.preset = Some(preset);
        self
    }

    /// Add a `--patch` overlay; overlays are applied in the order they are added.
    pub fn overlay(mut self, path: impl Into<PathBuf>) -> Self {
        self.overlays.push(path.into());
        self
    }

    /// Add several `--patch` overlays.
    pub fn overlays(mut self, paths: impl IntoIterator<Item = PathBuf>) -> Self {
        self.overlays.extend(paths);
        self
    }

    /// Compose the layers and build the plan.
    ///
    /// The order is: bundle layers, the profile preset, the profile patch,
    /// the user wide home patch and finally the `--patch` overlays. Later
    /// layers win over earlier ones.
    pub fn plan(&self) -> Result<BootPlan> {
        let mut diagnostics = Vec::new();
        let mut layers = Vec::new();
        let mut applied = Vec::new();

        for bundle in &self.bundles {
            match bundle.verify() {
                Ok(report) => {
                    if report.checked > 0 {
                        diagnostics.push(Diagnostic::new(
                            DiagnosticSeverity::Info,
                            "bundle.verified",
                            format!(
                                "bundle {} verified {} file(s), digest {}",
                                bundle.name(),
                                report.checked,
                                report.manifest_digest
                            ),
                        ));
                    }
                }
                Err(error) => diagnostics.push(Diagnostic::new(
                    DiagnosticSeverity::Error,
                    "bundle.integrity",
                    error.to_string(),
                )),
            }
            layers.push(Layer::Bundle(bundle.clone()));
            applied.push(AppliedPatch {
                kind: PatchKind::Bundle,
                origin: format!("bundle:{}", bundle.name()),
            });
        }

        if let Some(preset) = &self.preset {
            layers.push(Layer::Preset(preset.clone()));
            applied.push(AppliedPatch {
                kind: PatchKind::Profile,
                origin: format!("preset:{}", preset.name),
            });
        }

        let profile_patch = self.layout.profile_patch(&self.profile);
        if let Some(layer) = self.read_optional_patch(&profile_patch, &mut diagnostics)? {
            layers.push(layer);
            applied.push(AppliedPatch {
                kind: PatchKind::ProfilePatch,
                origin: profile_patch.display().to_string(),
            });
        }

        let home_patch = self.layout.home_patch();
        if let Some(layer) = self.read_optional_patch(&home_patch, &mut diagnostics)? {
            layers.push(layer);
            applied.push(AppliedPatch {
                kind: PatchKind::HomePatch,
                origin: home_patch.display().to_string(),
            });
        }

        for overlay in &self.overlays {
            match PresetPatch::load(overlay) {
                Ok(patch) => {
                    layers.push(Layer::Patch {
                        origin: overlay.display().to_string(),
                        patch,
                    });
                    applied.push(AppliedPatch {
                        kind: PatchKind::Overlay,
                        origin: overlay.display().to_string(),
                    });
                }
                Err(error) => diagnostics.push(Diagnostic::new(
                    DiagnosticSeverity::Error,
                    "overlay.unreadable",
                    error.to_string(),
                )),
            }
        }

        let plugin_state_path = self.layout.plugin_state(&self.profile);
        if let Some(layer) = self.read_plugin_state_layer(&plugin_state_path, &mut diagnostics)? {
            layers.push(layer);
            applied.push(AppliedPatch {
                kind: PatchKind::PluginState,
                origin: plugin_state_path.display().to_string(),
            });
        }

        let state = ProfileState::compose(&layers)?;
        let plugins = self.ordered_plugins(&state, &mut diagnostics);
        Ok(BootPlan {
            profile: self.profile.clone(),
            plugins,
            patches: applied,
            settings: state.settings,
            mcp_servers: state.mcp,
            skills: state.skills,
            diagnostics,
        })
    }

    /// Read the installed plugin state of the profile as a configuration layer.
    ///
    /// The layer only carries the enablement of the installed plugins, so the
    /// `plugins install/enable/disable/remove` commands are visible in the
    /// boot plan without changing the profile document itself.
    fn read_plugin_state_layer(
        &self,
        path: &PathBuf,
        diagnostics: &mut Vec<Diagnostic>,
    ) -> Result<Option<Layer>> {
        let text = match std::fs::read_to_string(path) {
            Ok(text) => text,
            Err(source) if source.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(source) => {
                diagnostics.push(Diagnostic::new(
                    DiagnosticSeverity::Error,
                    "plugins.unreadable",
                    BootError::io(path, source).to_string(),
                ));
                return Ok(None);
            }
        };
        let state: crate::plugin::PluginState = match serde_json::from_str(&text) {
            Ok(state) => state,
            Err(error) => {
                diagnostics.push(Diagnostic::new(
                    DiagnosticSeverity::Error,
                    "plugins.invalid",
                    error.to_string(),
                ));
                return Ok(None);
            }
        };
        let plugins = state
            .plugins
            .iter()
            .map(|(name, plugin)| (name.clone(), plugin.enabled))
            .collect::<BTreeMap<String, bool>>();
        if plugins.is_empty() {
            return Ok(None);
        }
        Ok(Some(Layer::Patch {
            origin: path.display().to_string(),
            patch: PresetPatch {
                settings: BTreeMap::new(),
                plugins,
                mcp: BTreeMap::new(),
                skills: BTreeMap::new(),
            },
        }))
    }

    fn read_optional_patch(
        &self,
        path: &PathBuf,
        diagnostics: &mut Vec<Diagnostic>,
    ) -> Result<Option<Layer>> {
        match PresetPatch::load(path) {
            Ok(patch) => Ok(Some(Layer::Patch {
                origin: path.display().to_string(),
                patch,
            })),
            Err(BootError::Io { source, .. }) if source.kind() == std::io::ErrorKind::NotFound => {
                Ok(None)
            }
            Err(error) => {
                diagnostics.push(Diagnostic::new(
                    DiagnosticSeverity::Error,
                    "patch.unreadable",
                    error.to_string(),
                ));
                Ok(None)
            }
        }
    }

    /// Order the plugins: bundle order first (respecting declared
    /// dependencies), then the remaining plugins alphabetically.
    fn ordered_plugins(
        &self,
        state: &ProfileState,
        diagnostics: &mut Vec<Diagnostic>,
    ) -> Vec<PluginPlan> {
        let mut ordered: Vec<String> = Vec::new();
        let mut seen: BTreeSet<String> = BTreeSet::new();

        for bundle in &self.bundles {
            let names: Vec<String> = bundle
                .manifest()
                .plugins
                .iter()
                .map(|plugin| plugin.name.clone())
                .collect();
            for name in sort_by_dependencies(&names, bundle) {
                if seen.insert(name.clone()) {
                    ordered.push(name);
                }
            }
        }
        for name in &state.plugin_order {
            if seen.insert(name.clone()) {
                ordered.push(name.clone());
            }
        }
        let mut rest: Vec<String> = state
            .plugins
            .keys()
            .filter(|name| !seen.contains(*name))
            .cloned()
            .collect();
        rest.sort();
        ordered.extend(rest);

        ordered
            .into_iter()
            .map(|name| {
                let entry = state.plugins.get(&name);
                let enabled = entry.map(|entry| entry.enabled).unwrap_or(false);
                if !enabled {
                    diagnostics.push(Diagnostic::new(
                        DiagnosticSeverity::Info,
                        "plugin.disabled",
                        format!("plugin {name} is disabled and will not be loaded"),
                    ));
                }
                let version = self
                    .bundles
                    .iter()
                    .flat_map(|bundle| bundle.manifest().plugins.iter())
                    .find(|plugin| plugin.name == name)
                    .and_then(|plugin| plugin.version.clone());
                PluginPlan {
                    name,
                    version,
                    enabled,
                    source: entry.map(|entry| entry.source.clone()).unwrap_or_default(),
                }
            })
            .collect()
    }
}

/// Sort plugin names so that declared dependencies come first.
///
/// The order is stable and deterministic: names that are not dependencies keep
/// their original relative order, and dependency cycles are broken
/// alphabetically.
fn sort_by_dependencies(names: &[String], bundle: &Bundle) -> Vec<String> {
    let mut result: Vec<String> = Vec::new();
    let mut visiting: BTreeSet<String> = BTreeSet::new();
    let mut visited: BTreeSet<String> = BTreeSet::new();

    fn visit(
        name: &str,
        bundle: &Bundle,
        result: &mut Vec<String>,
        visiting: &mut BTreeSet<String>,
        visited: &mut BTreeSet<String>,
    ) {
        if visited.contains(name) {
            return;
        }
        if !visiting.insert(name.to_string()) {
            // Dependency cycle: keep the deterministic order and stop here.
            return;
        }
        if let Some(plugin) = bundle.plugin(name) {
            let mut dependencies = plugin.requires.clone();
            dependencies.sort();
            for dependency in dependencies {
                if bundle.plugin(&dependency).is_some() {
                    visit(&dependency, bundle, result, visiting, visited);
                }
            }
        }
        visiting.remove(name);
        if visited.insert(name.to_string()) {
            result.push(name.to_string());
        }
    }

    for name in names {
        visit(name, bundle, &mut result, &mut visiting, &mut visited);
    }
    result
}
