//! Local plugin market: a directory holding a catalog of installable bundles.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use semver::Version;
use serde::{Deserialize, Serialize};

use crate::bundle::Bundle;
use crate::error::{BootError, Result};
use crate::plugin::PluginManager;

/// Conventional catalog file inside a market directory.
pub const CATALOG_FILE: &str = "market.yml";

/// One catalog entry.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MarketEntry {
    /// Entry name, unique inside the catalog.
    pub name: String,
    /// Version offered by the entry.
    pub version: Version,
    /// Human readable description.
    #[serde(default)]
    pub description: Option<String>,
    /// Tags used by the search.
    #[serde(default)]
    pub tags: Vec<String>,
    /// Directory of the bundle backing the entry, relative to the market root.
    pub bundle: PathBuf,
    /// Plugins the bundle installs.
    #[serde(default)]
    pub plugins: Vec<String>,
}

/// The catalog document.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct MarketCatalog {
    /// Catalog format version.
    #[serde(default)]
    pub format: u32,
    /// Entries of the catalog.
    #[serde(default)]
    pub entries: Vec<MarketEntry>,
}

/// A local market: a directory holding `market.yml` and the bundles.
#[derive(Debug, Clone)]
pub struct PluginMarket {
    root: PathBuf,
    catalog: MarketCatalog,
}

impl PluginMarket {
    /// Open the market rooted at `root`.
    pub fn open(root: impl AsRef<Path>) -> Result<Self> {
        let root = root.as_ref().to_path_buf();
        let catalog_path = root.join(CATALOG_FILE);
        let text = std::fs::read_to_string(&catalog_path)
            .map_err(|source| BootError::io(&catalog_path, source))?;
        let catalog: MarketCatalog = serde_yaml::from_str(&text)
            .map_err(|error| BootError::parse("yaml", &catalog_path, error.to_string()))?;
        Ok(PluginMarket { root, catalog })
    }

    /// Build a market over an already decoded catalog.
    pub fn from_catalog(root: impl Into<PathBuf>, catalog: MarketCatalog) -> Self {
        PluginMarket {
            root: root.into(),
            catalog,
        }
    }

    /// The market root directory.
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// The decoded catalog.
    pub fn catalog(&self) -> &MarketCatalog {
        &self.catalog
    }

    /// Every entry, ordered by name.
    pub fn entries(&self) -> Vec<&MarketEntry> {
        let mut entries: Vec<&MarketEntry> = self.catalog.entries.iter().collect();
        entries.sort_by(|left, right| left.name.cmp(&right.name));
        entries
    }

    /// Look up an entry by name.
    pub fn entry(&self, name: &str) -> Option<&MarketEntry> {
        self.catalog.entries.iter().find(|entry| entry.name == name)
    }

    /// Look up an entry, failing when it is unknown.
    pub fn require_entry(&self, name: &str) -> Result<&MarketEntry> {
        self.entry(name)
            .ok_or_else(|| BootError::MarketEntryNotFound(name.to_string()))
    }

    /// Search the catalog by free text and tags.
    ///
    /// The text matches the name, the description or any tag, case
    /// insensitively; every requested tag must be present.
    pub fn search(&self, query: Option<&str>, tags: &[String]) -> Vec<&MarketEntry> {
        let needle = query
            .map(str::to_lowercase)
            .filter(|value| !value.is_empty());
        self.entries()
            .into_iter()
            .filter(|entry| {
                let matches_text = match &needle {
                    None => true,
                    Some(needle) => {
                        entry.name.to_lowercase().contains(needle)
                            || entry
                                .description
                                .as_deref()
                                .map(|description| description.to_lowercase().contains(needle))
                                .unwrap_or(false)
                            || entry
                                .tags
                                .iter()
                                .any(|tag| tag.to_lowercase().contains(needle))
                    }
                };
                let matches_tags = tags.iter().all(|wanted| {
                    let wanted = wanted.to_lowercase();
                    entry.tags.iter().any(|tag| tag.to_lowercase() == wanted)
                });
                matches_text && matches_tags
            })
            .collect()
    }

    /// Load the bundle backing an entry.
    pub fn bundle(&self, entry: &MarketEntry) -> Result<Bundle> {
        let path = crate::paths::safe_join(&self.root, &entry.bundle).ok_or_else(|| {
            BootError::parse(
                "path",
                self.root.join(&entry.bundle),
                "bundle path must stay inside the market directory",
            )
        })?;
        Bundle::load(path)
    }

    /// Install every plugin of an entry into a profile.
    ///
    /// The plugins are installed in the order declared by the catalog entry.
    pub async fn install(
        &self,
        entry_name: &str,
        manager: &mut PluginManager,
    ) -> Result<Vec<String>> {
        let entry = self.require_entry(entry_name)?.clone();
        let bundle = self.bundle(&entry)?;
        let plugins = if entry.plugins.is_empty() {
            bundle
                .manifest()
                .plugins
                .iter()
                .map(|plugin| plugin.name.clone())
                .collect::<Vec<String>>()
        } else {
            entry.plugins.clone()
        };
        let mut installed = Vec::new();
        for plugin in plugins {
            manager.install_from_bundle(&bundle, &plugin).await?;
            installed.push(plugin);
        }
        Ok(installed)
    }

    /// Index of the entries by name, useful for diagnostics.
    pub fn index(&self) -> BTreeMap<&str, &MarketEntry> {
        self.entries()
            .into_iter()
            .map(|entry| (entry.name.as_str(), entry))
            .collect()
    }
}
