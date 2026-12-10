use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use tracing::info;

use crate::catalog::{SkillCatalog, SkillSummary};
use crate::error::{Result, SkillError, SkillErrorKind, SkillErrorReport};
use crate::model::{Skill, SkillScope};
use crate::parser::parse_skill_str;

/// Callback invoked whenever a skill body is loaded from disk.
pub type SkillLoadHook = Arc<dyn Fn(&Skill) + Send + Sync>;

/// Configuration for skill discovery.
///
/// Roots are scanned in precedence order: global, then project, then each
/// explicit directory. A skill found in a later root shadows the earlier one
/// with the same name.
#[derive(Clone, Debug, Default)]
pub struct SkillManagerConfig {
    /// Base directory of the global scope; `None` disables global discovery.
    pub dsh_home: Option<PathBuf>,
    /// Project root whose `.dsh/skills` directory is scanned.
    pub project_root: Option<PathBuf>,
    /// Additional directories scanned after the global and project roots.
    pub explicit_dirs: Vec<PathBuf>,
}

impl SkillManagerConfig {
    /// Builds a configuration with explicit roots only.
    pub fn new(
        dsh_home: Option<PathBuf>,
        project_root: Option<PathBuf>,
        explicit_dirs: Vec<PathBuf>,
    ) -> Self {
        Self {
            dsh_home,
            project_root,
            explicit_dirs,
        }
    }

    /// Reads `DSH_HOME` (falling back to `~/.dsh`) and the current directory.
    pub fn from_environment() -> Self {
        let dsh_home = std::env::var_os("DSH_HOME")
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".dsh")));
        let project_root = std::env::current_dir().ok();
        Self {
            dsh_home,
            project_root,
            explicit_dirs: Vec::new(),
        }
    }
}

/// One directory scanned by the manager.
#[derive(Clone, Debug)]
pub struct SkillRoot {
    /// Directory scanned for skills.
    pub path: PathBuf,
    /// Scope contributed by this root.
    pub scope: SkillScope,
}

/// Discovers, validates, and serves skills from local Markdown files.
pub struct SkillManager {
    config: SkillManagerConfig,
    roots: Vec<SkillRoot>,
    catalog: SkillCatalog,
    reports: Vec<SkillErrorReport>,
    hook: Option<SkillLoadHook>,
}

impl SkillManager {
    /// Creates a manager for the given configuration. Call
    /// [`SkillManager::refresh`] to populate the catalog.
    pub fn new(config: SkillManagerConfig) -> Self {
        let roots = build_roots(&config);
        Self {
            config,
            roots,
            catalog: SkillCatalog::new(),
            reports: Vec::new(),
            hook: None,
        }
    }

    /// Creates a manager configured from the environment.
    pub fn from_environment() -> Self {
        Self::new(SkillManagerConfig::from_environment())
    }

    /// Uses the caller's ordered roots and preserves their scope in the catalog.
    pub fn with_roots(mut self, roots: Vec<SkillRoot>) -> Self {
        self.roots = roots;
        self
    }

    /// Installs the callback notified whenever a skill body is loaded.
    pub fn set_load_hook(&mut self, hook: SkillLoadHook) {
        self.hook = Some(hook);
    }

    /// Returns the roots scanned by this manager, in precedence order.
    pub fn roots(&self) -> &[SkillRoot] {
        &self.roots
    }

    /// Returns the current catalog.
    pub fn catalog(&self) -> &SkillCatalog {
        &self.catalog
    }

    /// Returns the validation and discovery reports of the last refresh.
    pub fn reports(&self) -> &[SkillErrorReport] {
        &self.reports
    }

    /// Returns the manager configuration.
    pub fn config(&self) -> &SkillManagerConfig {
        &self.config
    }

    /// Rescans every root and replaces the catalog.
    ///
    /// Invalid skills are reported per file and skipped; the remaining skills
    /// stay available.
    pub async fn refresh(&mut self) -> Result<SkillCatalog> {
        let mut catalog = SkillCatalog::new();
        let mut reports = Vec::new();

        for root in self.roots.clone() {
            let files = match discover_files(&root.path) {
                Ok(files) => files,
                Err(error) => {
                    reports.push(SkillErrorReport::new(
                        None,
                        root.path.clone(),
                        SkillErrorKind::Discovery,
                        error.to_string(),
                    ));
                    continue;
                }
            };
            let mut seen_in_root: BTreeMap<String, PathBuf> = BTreeMap::new();
            for file in files {
                let raw = match std::fs::read_to_string(&file) {
                    Ok(raw) => raw,
                    Err(error) => {
                        reports.push(SkillErrorReport::new(
                            None,
                            file.clone(),
                            SkillErrorKind::Parse,
                            error.to_string(),
                        ));
                        continue;
                    }
                };
                let skill = match parse_skill_str(&raw, &file, root.scope.clone()) {
                    Ok(skill) => skill,
                    Err(error) => {
                        reports.push(SkillErrorReport::new(
                            None,
                            file.clone(),
                            SkillErrorKind::Parse,
                            error.to_string(),
                        ));
                        continue;
                    }
                };
                if let Err(message) = skill.validate() {
                    reports.push(SkillErrorReport::new(
                        Some(skill.name.clone()),
                        file.clone(),
                        SkillErrorKind::Validation,
                        message,
                    ));
                    continue;
                }
                if let Some(previous) = seen_in_root.get(&skill.name) {
                    reports.push(SkillErrorReport::new(
                        Some(skill.name.clone()),
                        file.clone(),
                        SkillErrorKind::Duplicate,
                        format!(
                            "skill \"{}\" is already defined in {}; this definition is ignored",
                            skill.name,
                            previous.display()
                        ),
                    ));
                    continue;
                }
                seen_in_root.insert(skill.name.clone(), file.clone());
                if let Some(previous) = catalog.remove(&skill.name) {
                    reports.push(SkillErrorReport::new(
                        Some(previous.name.clone()),
                        previous.path.clone(),
                        SkillErrorKind::Duplicate,
                        format!(
                            "skill \"{}\" from {} is shadowed by {}",
                            previous.name,
                            previous.path.display(),
                            file.display()
                        ),
                    ));
                }
                catalog.insert(skill);
            }
        }

        self.catalog = catalog;
        self.reports = reports;
        Ok(self.catalog.clone())
    }

    /// Lists every discovered skill, sorted by name.
    pub fn list(&self) -> Vec<&Skill> {
        self.catalog.list()
    }

    /// Lists catalog summaries, sorted by name.
    pub fn summaries(&self) -> Vec<SkillSummary> {
        self.catalog.summaries()
    }

    /// Returns the skill with the exact name.
    pub fn get(&self, name: &str) -> Option<&Skill> {
        self.catalog.get(name)
    }

    /// Finds skills whose name or description contains `query`.
    pub fn search(&self, query: &str) -> Vec<&Skill> {
        self.catalog.search(query)
    }

    /// Finds skills with an exact tag.
    pub fn find_by_tag(&self, tag: &str) -> Vec<&Skill> {
        self.catalog.find_by_tag(tag)
    }

    /// Removes a skill from the in-memory catalog.
    pub fn remove(&mut self, name: &str) -> Option<Skill> {
        self.catalog.remove(name)
    }

    /// Removes the skill loaded from `path` from the in-memory catalog.
    pub fn remove_path(&mut self, path: &Path) -> Option<Skill> {
        self.catalog.remove_path(path)
    }

    /// Loads the full body of a skill from disk, notifies the load hook, and
    /// emits a `SkillLoaded` tracing event.
    pub async fn load(&mut self, name: &str) -> Result<Skill> {
        if !Skill::is_valid_name(name) {
            return Err(SkillError::InvalidName(name.to_owned()));
        }
        let known = self
            .catalog
            .get(name)
            .ok_or_else(|| SkillError::NotFound(name.to_owned()))?;
        let path = known.path.clone();
        let scope = known.scope.clone();
        let raw =
            tokio::fs::read_to_string(&path)
                .await
                .map_err(|source| SkillError::ReadFailed {
                    path: path.clone(),
                    source,
                })?;
        let skill = parse_skill_str(&raw, &path, scope)?;
        if let Err(message) = skill.validate() {
            return Err(SkillError::InvalidField { path, message });
        }
        if skill.name != name {
            return Err(SkillError::InvalidName(skill.name));
        }
        self.catalog.insert(skill.clone());
        if let Some(hook) = &self.hook {
            hook(&skill);
        }
        info!(
            event = "SkillLoaded",
            skill = %skill.name,
            path = %skill.path.display(),
            "skill loaded"
        );
        Ok(skill)
    }

    /// Loads a skill and interpolates invocation arguments into its body.
    ///
    /// Emits a `SkillInvoked` tracing event.
    pub async fn invoke(
        &mut self,
        name: &str,
        arguments: &BTreeMap<String, String>,
    ) -> Result<Skill> {
        let mut skill = self.load(name).await?;
        skill.body = crate::prompt::interpolate_arguments(&skill.body, arguments);
        info!(
            event = "SkillInvoked",
            skill = %skill.name,
            path = %skill.path.display(),
            "skill invoked"
        );
        Ok(skill)
    }
}

fn build_roots(config: &SkillManagerConfig) -> Vec<SkillRoot> {
    let mut roots = Vec::new();
    if let Some(dsh_home) = &config.dsh_home {
        roots.push(SkillRoot {
            path: dsh_home.join("skills"),
            scope: SkillScope::Global,
        });
    }
    if let Some(project_root) = &config.project_root {
        roots.push(SkillRoot {
            path: project_root.join(".dsh").join("skills"),
            scope: SkillScope::Project,
        });
    }
    for directory in &config.explicit_dirs {
        roots.push(SkillRoot {
            path: directory.clone(),
            scope: SkillScope::Explicit,
        });
    }
    roots
}

/// Lists the skill files of one root.
///
/// Flat `*.md` files and directory bundles containing `SKILL.md` are accepted,
/// matching the reference harness.
fn discover_files(root: &Path) -> std::io::Result<Vec<PathBuf>> {
    if root.is_file() {
        return Ok(vec![root.to_path_buf()]);
    }
    if !root.exists() {
        return Ok(Vec::new());
    }
    let mut files = Vec::new();
    for entry in walkdir::WalkDir::new(root).follow_links(false) {
        let entry = match entry {
            Ok(entry) => entry,
            Err(error) => {
                if error.depth() == 0 {
                    return Err(error.into());
                }
                continue;
            }
        };
        if !entry.file_type().is_file() {
            continue;
        }
        let path = entry.path();
        let file_name = entry.file_name().to_string_lossy();
        if file_name == "SKILL.md" {
            files.push(path.to_path_buf());
            continue;
        }
        if entry.depth() == 1 && path.extension().is_some_and(|extension| extension == "md") {
            files.push(path.to_path_buf());
        }
    }
    files.sort();
    Ok(files)
}
