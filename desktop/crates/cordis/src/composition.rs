//! Profiles, bundles, patches and the resolution of a composition.
//!
//! The original harness composes a plugin tree from ordered layers: the
//! bundles of the profile, the patch of the profile, the patch of the home
//! directory and finally the overlays passed on the command line. Every layer
//! addresses rows by id and the last write wins; a patched `config` replaces
//! the previous configuration wholesale instead of being deep merged.

use crate::error::{CordisError, Result};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};

/// A row of the composed plugin tree.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct PluginEntry {
    /// Identifier used by patches to address the row.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    /// Name of the plugin implementation.
    pub name: String,
    /// Configuration passed to the plugin.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub config: Option<serde_yaml::Value>,
    /// Whether the row is dormant.
    #[serde(default)]
    pub disabled: bool,
    /// Whether the row is a group whose children live in its `config`.
    #[serde(default)]
    pub group: bool,
    /// Ids of the rows this row depends on.
    #[serde(default)]
    pub requires: Vec<String>,
    /// Ids of the services this row provides.
    #[serde(default)]
    pub provides: Vec<String>,
}

impl PluginEntry {
    /// Identifier of the row, falling back to the plugin name.
    pub fn key(&self) -> &str {
        self.id.as_deref().unwrap_or(&self.name)
    }
}

/// A patch applied to the composed rows.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PatchEntry {
    /// Target row id. Required for patches that are not pure insertions.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    /// Asserted plugin name of the target row.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// Replacement configuration; it replaces the previous one wholesale.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub config: Option<serde_yaml::Value>,
    /// Replacement dormant flag.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub disabled: Option<bool>,
    /// Rows appended by this patch, either at the root or inside the group
    /// addressed by `id`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub insert: Option<Vec<PluginEntry>>,
}

/// A YAML patch document: a list of patch entries.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Patch {
    /// Entries of the patch, applied in order.
    pub entries: Vec<PatchEntry>,
}

impl Patch {
    /// Parses a patch from a YAML document.
    ///
    /// Both a list of patch entries and a single patch entry are accepted.
    pub fn from_yaml_str(source: &str) -> Result<Self> {
        let value: serde_yaml::Value = serde_yaml::from_str(source)?;
        Self::from_value(value)
    }

    /// Reads and parses a patch file.
    pub fn from_file(path: impl AsRef<Path>) -> Result<Self> {
        let source = std::fs::read_to_string(path)?;
        Self::from_yaml_str(&source)
    }

    fn from_value(value: serde_yaml::Value) -> Result<Self> {
        match value {
            serde_yaml::Value::Sequence(sequence) => {
                let mut entries = Vec::with_capacity(sequence.len());
                for item in sequence {
                    entries.push(serde_yaml::from_value(item)?);
                }
                Ok(Self { entries })
            }
            serde_yaml::Value::Mapping(mut mapping) => {
                if let Some(serde_yaml::Value::Sequence(sequence)) = mapping.remove("patches") {
                    let mut entries = Vec::with_capacity(sequence.len());
                    for item in sequence {
                        entries.push(serde_yaml::from_value(item)?);
                    }
                    return Ok(Self { entries });
                }
                if let Some(serde_yaml::Value::Sequence(sequence)) = mapping.remove("patch") {
                    let mut entries = Vec::with_capacity(sequence.len());
                    for item in sequence {
                        entries.push(serde_yaml::from_value(item)?);
                    }
                    return Ok(Self { entries });
                }
                Ok(Self {
                    entries: vec![serde_yaml::from_value(serde_yaml::Value::Mapping(mapping))?],
                })
            }
            _ => Err(CordisError::InvalidComposition(String::from(
                "a patch must be a list of patch entries",
            ))),
        }
    }
}

/// A bundle: a named list of patches.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Bundle {
    /// Name of the bundle.
    #[serde(default)]
    pub name: String,
    /// Patch files of the bundle, relative to `root`.
    #[serde(default)]
    pub patches: Vec<PathBuf>,
    /// Directory the patch paths are relative to.
    #[serde(default, skip_serializing_if = "path_is_empty")]
    pub root: PathBuf,
}

impl Bundle {
    /// Reads a bundle manifest from YAML.
    pub fn from_yaml_str(source: &str) -> Result<Self> {
        Ok(serde_yaml::from_str(source)?)
    }

    /// Reads a bundle manifest from a YAML file.
    pub fn from_file(path: impl AsRef<Path>) -> Result<Self> {
        let source = std::fs::read_to_string(path)?;
        Self::from_yaml_str(&source)
    }
}

/// A profile: the ordered bundles it stacks and its own patches.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Profile {
    /// Name of the profile.
    #[serde(default)]
    pub name: String,
    /// Bundles stacked by the profile, in order.
    #[serde(default)]
    pub bundles: Vec<String>,
    /// Patch files of the profile, relative to `root`.
    #[serde(default)]
    pub patches: Vec<PathBuf>,
    /// Directory the patch paths are relative to.
    #[serde(default, skip_serializing_if = "path_is_empty")]
    pub root: PathBuf,
}

impl Profile {
    /// Reads a profile manifest from YAML.
    pub fn from_yaml_str(source: &str) -> Result<Self> {
        Ok(serde_yaml::from_str(source)?)
    }

    /// Reads a profile manifest from a YAML file.
    pub fn from_file(path: impl AsRef<Path>) -> Result<Self> {
        let source = std::fs::read_to_string(path)?;
        Self::from_yaml_str(&source)
    }
}

/// Applies a patch to the composed rows.
///
/// Insertions append rows at the root, or inside the group addressed by the
/// patch id. Other patches replace the fields they declare on the addressed
/// row; `config` is replaced wholesale.
pub fn apply_patch(rows: &mut Vec<PluginEntry>, patch: &Patch) -> Result<()> {
    for entry in &patch.entries {
        if let Some(inserted) = &entry.insert {
            if let Some(id) = &entry.id
                && let Some(group) = rows
                    .iter_mut()
                    .find(|row| row.id.as_deref() == Some(id.as_str()) && row.group)
            {
                let config = group
                    .config
                    .get_or_insert_with(|| serde_yaml::Value::Sequence(Vec::new()));
                let sequence = config.as_sequence_mut().ok_or_else(|| {
                    CordisError::InvalidComposition(format!(
                        "group `{id}` does not hold a list of rows"
                    ))
                })?;
                for row in inserted {
                    sequence.push(serde_yaml::to_value(row)?);
                }
                continue;
            }
            for row in inserted {
                rows.push(row.clone());
            }
            continue;
        }

        let id = entry.id.as_deref().ok_or_else(|| {
            CordisError::InvalidComposition(String::from(
                "a patch without `insert` must address a row by id",
            ))
        })?;
        let row = rows
            .iter_mut()
            .find(|row| row.id.as_deref() == Some(id))
            .ok_or_else(|| CordisError::UnknownPatchTarget(id.to_owned()))?;
        if let Some(name) = &entry.name
            && &row.name != name
        {
            return Err(CordisError::PatchNameMismatch {
                id: id.to_owned(),
                expected: name.clone(),
                actual: row.name.clone(),
            });
        }
        if let Some(config) = &entry.config {
            row.config = Some(config.clone());
        }
        if let Some(disabled) = entry.disabled {
            row.disabled = disabled;
        }
    }
    Ok(())
}

/// Resolves the rows of a profile into the final composition.
///
/// The layers are applied in the order used by the original harness: bundles,
/// profile patch, home patch and finally the overlays.
pub fn resolve(
    profile: &Profile,
    bundles: &BTreeMap<String, Bundle>,
    home_patch: Option<&Path>,
    overlays: &[PathBuf],
) -> Result<Vec<PluginEntry>> {
    let mut rows: Vec<PluginEntry> = Vec::new();

    for bundle_name in &profile.bundles {
        let bundle = bundles
            .get(bundle_name)
            .ok_or_else(|| CordisError::UnknownBundle(bundle_name.clone()))?;
        for patch_path in &bundle.patches {
            let path = resolve_path(&bundle.root, patch_path);
            apply_patch(&mut rows, &Patch::from_file(path)?)?;
        }
    }

    for patch_path in &profile.patches {
        let path = resolve_path(&profile.root, patch_path);
        apply_patch(&mut rows, &Patch::from_file(path)?)?;
    }

    if let Some(home_patch) = home_patch {
        apply_patch(&mut rows, &Patch::from_file(home_patch)?)?;
    }

    for overlay in overlays {
        apply_patch(&mut rows, &Patch::from_file(overlay)?)?;
    }

    let flattened = flatten(rows)?;
    order_by_dependencies(flattened)
}

#[allow(clippy::ptr_arg)]
fn path_is_empty(path: &PathBuf) -> bool {
    path.as_os_str().is_empty()
}

fn resolve_path(root: &Path, path: &Path) -> PathBuf {
    if path.is_absolute() {
        path.to_path_buf()
    } else {
        root.join(path)
    }
}

/// Expands group rows into plain rows, keeping the declaration order.
fn flatten(rows: Vec<PluginEntry>) -> Result<Vec<PluginEntry>> {
    let mut flattened = Vec::with_capacity(rows.len());
    for row in rows {
        if row.group
            && let Some(config) = &row.config
            && let Some(sequence) = config.as_sequence()
        {
            for item in sequence {
                flattened.push(serde_yaml::from_value(item.clone())?);
            }
            continue;
        }
        flattened.push(row);
    }
    Ok(flattened)
}

/// Sorts the rows so that every dependency precedes the rows requiring it.
///
/// Rows that depend on a dormant row are dormant as well, mirroring the
/// service driven activation of the original loader.
pub fn order_by_dependencies(rows: Vec<PluginEntry>) -> Result<Vec<PluginEntry>> {
    let known: HashMap<String, bool> = rows
        .iter()
        .map(|row| (row.key().to_owned(), row.disabled))
        .collect();

    let mut disabled: HashSet<String> = known
        .iter()
        .filter(|(_, dormant)| **dormant)
        .map(|(id, _)| id.clone())
        .collect();

    // A requirement is satisfied by a row with that id or by a row providing
    // that id; a dormant provider leaves its dependents dormant as well.
    let provided_by: HashMap<String, Vec<String>> = rows
        .iter()
        .map(|row| (row.key().to_owned(), row.provides.clone()))
        .collect();

    let provider_dormant = |requirement: &str| -> Option<bool> {
        known
            .iter()
            .find(|(id, _)| {
                provided_by
                    .get(*id)
                    .is_some_and(|provides| provides.iter().any(|provided| provided == requirement))
            })
            .map(|(_, dormant)| *dormant)
    };

    loop {
        let mut changed = false;
        for row in &rows {
            let key = row.key().to_owned();
            if disabled.contains(&key) {
                continue;
            }
            let dormant_dependency = row.requires.iter().any(|requirement| {
                disabled.contains(requirement)
                    || provider_dormant(requirement).is_some_and(|dormant| dormant)
            });
            if dormant_dependency {
                disabled.insert(key);
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }

    let mut rows = rows;
    for row in &mut rows {
        if disabled.contains(row.key()) {
            row.disabled = true;
        }
    }

    for row in &rows {
        if row.disabled {
            continue;
        }
        for requirement in &row.requires {
            let satisfied =
                known.contains_key(requirement) || provider_dormant(requirement).is_some();
            if !satisfied {
                return Err(CordisError::MissingDependency {
                    id: row.key().to_owned(),
                    dependency: requirement.clone(),
                });
            }
        }
    }

    let mut ordered: Vec<PluginEntry> = Vec::with_capacity(rows.len());
    let mut emitted: HashSet<String> = HashSet::new();
    let mut emitted_provides: HashSet<String> = HashSet::new();
    let mut remaining = rows;
    while !remaining.is_empty() {
        let position = remaining.iter().position(|row| {
            row.requires.iter().all(|requirement| {
                emitted.contains(requirement) || emitted_provides.contains(requirement)
            })
        });
        let Some(position) = position else {
            let cycle = remaining
                .iter()
                .map(|row| row.key().to_owned())
                .collect::<Vec<_>>()
                .join(", ");
            return Err(CordisError::DependencyCycle(cycle));
        };
        let row = remaining.remove(position);
        emitted.insert(row.key().to_owned());
        emitted_provides.extend(row.provides.iter().cloned());
        ordered.push(row);
    }
    Ok(ordered)
}

#[cfg(test)]
mod tests {
    use super::{Patch, PluginEntry, apply_patch, order_by_dependencies};

    fn row(id: &str, name: &str) -> PluginEntry {
        PluginEntry {
            id: Some(id.to_owned()),
            name: name.to_owned(),
            ..PluginEntry::default()
        }
    }

    #[test]
    fn a_patch_replaces_the_configuration_wholesale() {
        let patch = Patch::from_yaml_str(
            r#"
- id: alpha
  config:
    mode: slow
"#,
        )
        .expect("patch parses");

        let mut rows = vec![PluginEntry {
            id: Some("alpha".to_owned()),
            name: "alpha-plugin".to_owned(),
            config: Some(serde_yaml::from_str("mode: fast\nretries: 3").expect("config parses")),
            ..PluginEntry::default()
        }];

        apply_patch(&mut rows, &patch).expect("patch applies");

        let config = rows[0].config.as_ref().expect("config is present");
        assert_eq!(
            config.get("mode").and_then(|value| value.as_str()),
            Some("slow")
        );
        assert!(config.get("retries").is_none());
    }

    #[test]
    fn a_patch_targeting_an_unknown_row_fails() {
        let patch =
            Patch::from_yaml_str("- id: missing\n  disabled: true\n").expect("patch parses");
        let error = apply_patch(&mut Vec::new(), &patch).expect_err("target is unknown");
        assert!(
            matches!(error, super::super::CordisError::UnknownPatchTarget(id) if id == "missing")
        );
    }

    #[test]
    fn dependencies_are_sorted_before_their_dependents() {
        let mut consumer = row("consumer", "consumer-plugin");
        consumer.requires = vec!["provider".to_owned()];
        let provider = row("provider", "provider-plugin");

        let ordered = order_by_dependencies(vec![consumer, provider]).expect("rows are ordered");
        let ids: Vec<&str> = ordered
            .iter()
            .map(|entry| entry.id.as_deref().unwrap_or_default())
            .collect();
        assert_eq!(ids, vec!["provider", "consumer"]);
    }

    #[test]
    fn a_dependency_cycle_is_reported() {
        let mut first = row("first", "first-plugin");
        first.requires = vec!["second".to_owned()];
        let mut second = row("second", "second-plugin");
        second.requires = vec!["first".to_owned()];

        let error = order_by_dependencies(vec![first, second]).expect_err("cycle is detected");
        assert!(matches!(
            error,
            super::super::CordisError::DependencyCycle(_)
        ));
    }
}
