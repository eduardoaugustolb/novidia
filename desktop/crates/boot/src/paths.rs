//! Filesystem layout of the harness home directory.
//!
//! Every path is derived from a single root so a host can relocate the whole
//! installation (tests, portable mode, another user) through one environment
//! variable.

use std::path::{Path, PathBuf};

/// Environment variable that overrides the harness home directory.
pub const HOME_ENV: &str = "DSH_HOME";

/// Name of the harness home directory inside the user home directory.
pub const HOME_DIR_NAME: &str = ".novidia";

/// Layout of the harness home directory.
#[derive(Debug, Clone)]
pub struct Layout {
    /// Root of the harness home.
    pub root: PathBuf,
}

impl Layout {
    /// Build a layout rooted at `root`.
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Layout { root: root.into() }
    }

    /// Resolve the layout from the environment: `DSH_HOME` when set, otherwise
    /// `~/.novidia`.
    pub fn from_env() -> Self {
        if let Some(value) = std::env::var_os(HOME_ENV)
            && !value.is_empty()
        {
            return Layout::new(PathBuf::from(value));
        }
        let base = dirs::home_dir().unwrap_or_else(|| PathBuf::from("."));
        Layout::new(base.join(HOME_DIR_NAME))
    }

    /// Directory holding the named presets.
    pub fn presets_dir(&self) -> PathBuf {
        self.root.join("presets")
    }

    /// Directory holding the user profiles.
    pub fn profiles_dir(&self) -> PathBuf {
        self.root.join("profiles")
    }

    /// Directory of one profile.
    pub fn profile_dir(&self, profile: &str) -> PathBuf {
        self.profiles_dir().join(profile)
    }

    /// The patch layer of one profile.
    pub fn profile_patch(&self, profile: &str) -> PathBuf {
        self.profile_dir(profile).join("patch.yml")
    }

    /// The patch layer shared by every profile.
    pub fn home_patch(&self) -> PathBuf {
        self.root.join("patch.yml")
    }

    /// File storing the plugin manager state of one profile.
    pub fn plugin_state(&self, profile: &str) -> PathBuf {
        self.profile_dir(profile).join("plugins.json")
    }

    /// Directory holding the local plugin market catalog.
    pub fn market_dir(&self) -> PathBuf {
        self.root.join("market")
    }

    /// The market catalog document.
    pub fn market_catalog(&self) -> PathBuf {
        self.market_dir().join("market.yml")
    }

    /// Path of a named preset document.
    pub fn preset(&self, name: &str) -> PathBuf {
        self.presets_dir().join(format!("{name}.yml"))
    }
}

/// Resolve the default harness home layout.
pub fn layout() -> Layout {
    Layout::from_env()
}

/// Resolve a path relative to `base`, rejecting absolute paths and escapes.
pub fn safe_join(base: &Path, relative: &Path) -> Option<PathBuf> {
    if relative.is_absolute() {
        return None;
    }
    let mut out = base.to_path_buf();
    for component in relative.components() {
        match component {
            std::path::Component::Normal(part) => out.push(part),
            std::path::Component::CurDir => {}
            _ => return None,
        }
    }
    Some(out)
}
