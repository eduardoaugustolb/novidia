//! Bundles: versioned sets of plugins, MCP servers, skills and patches.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use semver::Version;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::error::{BootError, Result};
use crate::paths::safe_join;
use crate::preset::PresetPatch;

/// Conventional manifest file name inside a bundle directory.
pub const MANIFEST_FILE: &str = "bundle.yml";

/// Manifest of a bundle.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BundleManifest {
    /// Bundle name, unique inside a profile.
    pub name: String,
    /// Bundle version.
    pub version: Version,
    /// Human readable description.
    #[serde(default)]
    pub description: Option<String>,
    /// Settings contributed by the bundle.
    #[serde(default)]
    pub settings: BTreeMap<String, serde_json::Value>,
    /// Plugins shipped by the bundle.
    #[serde(default)]
    pub plugins: Vec<BundlePlugin>,
    /// MCP servers shipped by the bundle.
    #[serde(default)]
    pub mcp: Vec<McpServer>,
    /// Skills shipped by the bundle.
    #[serde(default)]
    pub skills: Vec<SkillEntry>,
    /// Patch documents shipped by the bundle.
    #[serde(default)]
    pub patches: Vec<BundlePatch>,
}

/// One plugin declared by a bundle.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BundlePlugin {
    /// Plugin package name.
    pub name: String,
    /// Plugin version, when the bundle pins one.
    #[serde(default)]
    pub version: Option<Version>,
    /// Path of the plugin content, relative to the bundle root.
    #[serde(default)]
    pub path: Option<PathBuf>,
    /// Expected `sha256` of the plugin content.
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
    /// Plugins that must be enabled before this one.
    #[serde(default)]
    pub requires: Vec<String>,
}

/// An MCP server declaration.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct McpServer {
    /// Server name.
    pub name: String,
    /// Executable used to start a stdio server.
    #[serde(default)]
    pub command: Option<String>,
    /// Arguments of the executable.
    #[serde(default)]
    pub args: Vec<String>,
    /// Environment variables of the server.
    #[serde(default)]
    pub env: BTreeMap<String, String>,
    /// HTTP endpoint of a remote server.
    #[serde(default)]
    pub url: Option<String>,
    /// Whether the server starts with the harness.
    #[serde(default)]
    pub enabled: bool,
}

impl McpServer {
    /// Whether the server can actually be started.
    pub fn is_runnable(&self) -> bool {
        self.enabled && (self.command.is_some() || self.url.is_some())
    }
}

/// A skill declaration.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkillEntry {
    /// Skill name.
    pub name: String,
    /// Path of the skill content, relative to its owner.
    #[serde(default)]
    pub path: Option<PathBuf>,
    /// Expected `sha256` of the skill content.
    #[serde(default)]
    pub sha256: Option<String>,
    /// Human readable description.
    #[serde(default)]
    pub description: Option<String>,
}

/// A patch document shipped by a bundle.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BundlePatch {
    /// Optional name; defaults to the file stem.
    #[serde(default)]
    pub name: Option<String>,
    /// Path of the patch document, relative to the bundle root.
    pub path: PathBuf,
    /// Expected `sha256` of the patch document.
    #[serde(default)]
    pub sha256: Option<String>,
}

/// Result of an integrity verification.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BundleReport {
    /// Number of files checked.
    pub checked: usize,
    /// Digest of the manifest.
    pub manifest_digest: String,
}

/// A bundle loaded from disk.
#[derive(Debug, Clone)]
pub struct Bundle {
    root: PathBuf,
    manifest: BundleManifest,
    digest: String,
}

impl Bundle {
    /// Load `bundle.yml` from `root`.
    pub fn load(root: impl AsRef<Path>) -> Result<Self> {
        let root = root.as_ref().to_path_buf();
        let manifest_path = root.join(MANIFEST_FILE);
        let text = std::fs::read_to_string(&manifest_path)
            .map_err(|source| BootError::io(&manifest_path, source))?;
        let manifest: BundleManifest = serde_yaml::from_str(&text)
            .map_err(|error| BootError::parse("yaml", &manifest_path, error.to_string()))?;
        Self::from_manifest(root, manifest)
    }

    /// Build a bundle from an already decoded manifest.
    pub fn from_manifest(root: impl Into<PathBuf>, manifest: BundleManifest) -> Result<Self> {
        let digest = manifest_digest(&manifest)?;
        Ok(Bundle {
            root: root.into(),
            manifest,
            digest,
        })
    }

    /// The bundle root directory.
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// The decoded manifest.
    pub fn manifest(&self) -> &BundleManifest {
        &self.manifest
    }

    /// Bundle name.
    pub fn name(&self) -> &str {
        &self.manifest.name
    }

    /// Bundle version.
    pub fn version(&self) -> &Version {
        &self.manifest.version
    }

    /// Digest of the manifest, stable across runs.
    pub fn digest(&self) -> &str {
        &self.digest
    }

    /// Look up a plugin declared by the bundle.
    pub fn plugin(&self, name: &str) -> Option<&BundlePlugin> {
        self.manifest
            .plugins
            .iter()
            .find(|plugin| plugin.name == name)
    }

    /// Resolve a path declared by the bundle, rejecting escapes.
    pub fn resolve(&self, relative: &Path) -> Result<PathBuf> {
        safe_join(&self.root, relative).ok_or_else(|| {
            BootError::parse(
                "path",
                self.root.join(relative),
                "path must stay inside the bundle directory",
            )
        })
    }

    /// Verify every declared hash of the bundle.
    pub fn verify(&self) -> Result<BundleReport> {
        let mut checked = 0usize;
        for plugin in &self.manifest.plugins {
            if let (Some(relative), Some(expected)) = (&plugin.path, &plugin.sha256) {
                let path = self.resolve(relative)?;
                verify_hash(&path, expected)?;
                checked += 1;
            }
            for skill in &plugin.skills {
                if let (Some(relative), Some(expected)) = (&skill.path, &skill.sha256) {
                    let path = self.resolve(relative)?;
                    verify_hash(&path, expected)?;
                    checked += 1;
                }
            }
        }
        for skill in &self.manifest.skills {
            if let (Some(relative), Some(expected)) = (&skill.path, &skill.sha256) {
                let path = self.resolve(relative)?;
                verify_hash(&path, expected)?;
                checked += 1;
            }
        }
        for patch in &self.manifest.patches {
            if let Some(expected) = &patch.sha256 {
                let path = self.resolve(&patch.path)?;
                verify_hash(&path, expected)?;
                checked += 1;
            }
        }
        Ok(BundleReport {
            checked,
            manifest_digest: self.digest.clone(),
        })
    }

    /// Read and decode a patch document shipped by the bundle.
    pub fn read_patch(&self, patch: &BundlePatch) -> Result<PresetPatch> {
        let path = self.resolve(&patch.path)?;
        let text = std::fs::read_to_string(&path).map_err(|source| BootError::io(&path, source))?;
        if let Some(expected) = &patch.sha256 {
            verify_hash(&path, expected)?;
        }
        serde_yaml::from_str(&text)
            .map_err(|error| BootError::parse("yaml", &path, error.to_string()))
    }

    /// Project the bundle into a configuration layer.
    pub fn as_layer(&self) -> PresetPatch {
        let mut layer = PresetPatch {
            settings: self.manifest.settings.clone(),
            ..PresetPatch::default()
        };
        for plugin in &self.manifest.plugins {
            layer.plugins.insert(plugin.name.clone(), true);
            for server in &plugin.mcp {
                layer.mcp.insert(server.name.clone(), server.clone());
            }
            for skill in &plugin.skills {
                layer.skills.insert(skill.name.clone(), skill.clone());
            }
        }
        for server in &self.manifest.mcp {
            layer.mcp.insert(server.name.clone(), server.clone());
        }
        for skill in &self.manifest.skills {
            layer.skills.insert(skill.name.clone(), skill.clone());
        }
        layer
    }
}

/// Compute the `sha256` of a byte slice.
pub fn sha256_hex(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

/// Digest of a manifest, independent of the manifest's source formatting.
pub fn manifest_digest(manifest: &BundleManifest) -> Result<String> {
    let canonical = serde_json::to_vec(manifest)
        .map_err(|error| BootError::parse("json", MANIFEST_FILE, error.to_string()))?;
    Ok(hex::encode(Sha256::digest(canonical)))
}

/// Compute the `sha256` of a file or of a directory tree.
///
/// A directory digest hashes every regular file in path order, mixing the
/// relative path and the file content, so renames and reorderings change it.
pub fn hash_path(path: &Path) -> Result<String> {
    let metadata = std::fs::metadata(path).map_err(|source| BootError::io(path, source))?;
    if metadata.is_file() {
        let bytes = std::fs::read(path).map_err(|source| BootError::io(path, source))?;
        return Ok(hex::encode(Sha256::digest(bytes)));
    }
    if !metadata.is_dir() {
        return Err(BootError::parse(
            "path",
            path,
            "only regular files and directories can be hashed",
        ));
    }
    let mut files = Vec::new();
    collect_files(path, path, &mut files)?;
    files.sort();
    let mut hasher = Sha256::new();
    for relative in files {
        let bytes =
            std::fs::read(path.join(&relative)).map_err(|source| BootError::io(path, source))?;
        hasher.update(relative.to_string_lossy().as_bytes());
        hasher.update([0u8]);
        hasher.update(Sha256::digest(bytes));
        hasher.update([0u8]);
    }
    Ok(hex::encode(hasher.finalize()))
}

fn collect_files(base: &Path, dir: &Path, out: &mut Vec<PathBuf>) -> Result<()> {
    let entries = std::fs::read_dir(dir).map_err(|source| BootError::io(dir, source))?;
    for entry in entries {
        let entry = entry.map_err(|source| BootError::io(dir, source))?;
        let path = entry.path();
        let file_type = entry
            .file_type()
            .map_err(|source| BootError::io(&path, source))?;
        if file_type.is_dir() {
            collect_files(base, &path, out)?;
        } else if file_type.is_file() {
            let relative = path
                .strip_prefix(base)
                .map_err(|error| BootError::parse("path", &path, error.to_string()))?
                .to_path_buf();
            out.push(relative);
        }
    }
    Ok(())
}

/// Check that the content of `path` hashes to `expected`.
///
/// The expected value may be prefixed with `sha256:`.
pub fn verify_hash(path: &Path, expected: &str) -> Result<()> {
    let expected = expected
        .strip_prefix("sha256:")
        .unwrap_or(expected)
        .trim()
        .to_ascii_lowercase();
    let actual = hash_path(path)?;
    if actual != expected {
        return Err(BootError::Integrity {
            path: path.to_path_buf(),
            expected,
            actual,
        });
    }
    Ok(())
}
