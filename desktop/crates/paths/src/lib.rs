//! One migration policy for the backend, terminal and desktop.
use std::env;
use std::ffi::OsString;
use std::path::{Path, PathBuf};

pub fn var_os(name: &str) -> Option<OsString> {
    env::var_os(name).or_else(|| {
        let suffix = name.strip_prefix("IVVO_")?;
        env::var_os(format!("NOVIDIA_{suffix}"))
    })
}

pub fn var(name: &str) -> Result<String, env::VarError> {
    var_os(name)
        .ok_or(env::VarError::NotPresent)?
        .into_string()
        .map_err(env::VarError::NotUnicode)
}

fn existing(base: &Path, current: &str, previous: &str) -> PathBuf {
    let path = base.join(current);
    let legacy = base.join(previous);
    if !path.exists() && legacy.is_dir() {
        legacy
    } else {
        path
    }
}

pub fn dot_dir(base: impl AsRef<Path>) -> PathBuf {
    existing(base.as_ref(), ".ivvo", ".novidia")
}

pub fn state_dir(base: impl AsRef<Path>) -> PathBuf {
    existing(base.as_ref(), "ivvo", "novidia")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn existing_profiles_are_reused_in_place_until_ivvo_exists() -> std::io::Result<()> {
        let base = env::temp_dir().join(format!("ivvo-paths-{}", std::process::id()));
        fs::create_dir(&base)?;
        assert_eq!(dot_dir(&base), base.join(".ivvo"));
        fs::create_dir(base.join(".novidia"))?;
        fs::create_dir(base.join("novidia"))?;
        assert_eq!(dot_dir(&base), base.join(".novidia"));
        assert_eq!(state_dir(&base), base.join("novidia"));
        fs::create_dir(base.join(".ivvo"))?;
        fs::create_dir(base.join("ivvo"))?;
        assert_eq!(dot_dir(&base), base.join(".ivvo"));
        assert_eq!(state_dir(&base), base.join("ivvo"));
        fs::remove_dir_all(base)
    }
}
