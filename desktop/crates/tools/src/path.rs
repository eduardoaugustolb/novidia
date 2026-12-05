use std::path::{Component, Path, PathBuf};

use crate::error::{Result, ToolError};

pub(crate) async fn resolve_path(
    requested: &Path,
    root: &Path,
    allow_outside_root: bool,
) -> Result<PathBuf> {
    if requested.as_os_str().is_empty() {
        return Err(ToolError::InvalidArguments("path must not be empty".into()));
    }
    let joined = if requested.is_absolute() {
        requested.to_path_buf()
    } else {
        root.join(requested)
    };
    let normalized = normalize_lexically(&joined);

    if !allow_outside_root && !normalized.starts_with(root) {
        return Err(ToolError::PathEscape(normalized));
    }

    reject_symlink_components(&normalized, root).await?;
    Ok(normalized)
}

pub(crate) async fn resolve_existing(
    requested: &Path,
    root: &Path,
    allow_outside_root: bool,
) -> Result<PathBuf> {
    let candidate = resolve_path(requested, root, allow_outside_root).await?;
    let metadata = tokio::fs::symlink_metadata(&candidate)
        .await
        .map_err(|source| crate::error::io_error(&candidate, source))?;
    if metadata.file_type().is_symlink() {
        return Err(ToolError::SymlinkTraversal(candidate));
    }
    Ok(candidate)
}

pub(crate) async fn resolve_for_write(
    requested: &Path,
    root: &Path,
    allow_outside_root: bool,
) -> Result<PathBuf> {
    let candidate = resolve_path(requested, root, allow_outside_root).await?;
    let mut ancestor = candidate.as_path();
    let mut suffix = Vec::new();
    loop {
        match tokio::fs::symlink_metadata(ancestor).await {
            Ok(metadata) => {
                if metadata.file_type().is_symlink() {
                    return Err(ToolError::SymlinkTraversal(ancestor.to_path_buf()));
                }
                break;
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                let Some(name) = ancestor.file_name() else {
                    return Err(ToolError::NotFound(candidate));
                };
                suffix.push(name.to_os_string());
                let Some(parent) = ancestor.parent() else {
                    return Err(ToolError::NotFound(candidate));
                };
                ancestor = parent;
            }
            Err(source) => return Err(crate::error::io_error(ancestor, source)),
        }
    }
    let canonical_ancestor = tokio::fs::canonicalize(ancestor)
        .await
        .map_err(|source| crate::error::io_error(ancestor, source))?;
    if !allow_outside_root && !canonical_ancestor.starts_with(root) {
        return Err(ToolError::PathEscape(canonical_ancestor));
    }
    let mut resolved = canonical_ancestor;
    for part in suffix.into_iter().rev() {
        resolved.push(part);
    }
    Ok(resolved)
}

pub(crate) fn relative_to_root(path: &Path, root: &Path) -> String {
    path.strip_prefix(root)
        .unwrap_or(path)
        .to_string_lossy()
        .replace('\\', "/")
}

fn normalize_lexically(path: &Path) -> PathBuf {
    let mut result = PathBuf::new();
    for component in path.components() {
        match component {
            Component::Prefix(prefix) => result.push(prefix.as_os_str()),
            Component::RootDir => result.push(std::path::MAIN_SEPARATOR.to_string()),
            Component::CurDir => {}
            Component::ParentDir => {
                if !result.pop() {
                    result.push("..");
                }
            }
            Component::Normal(part) => result.push(part),
        }
    }
    result
}

async fn reject_symlink_components(path: &Path, root: &Path) -> Result<()> {
    let (base, relative) = match path.strip_prefix(root) {
        Ok(relative) => (root.to_path_buf(), relative.to_path_buf()),
        Err(_) => (
            PathBuf::from(std::path::MAIN_SEPARATOR.to_string()),
            path.to_path_buf(),
        ),
    };
    let mut current = base;
    for component in relative.components() {
        let Component::Normal(part) = component else {
            continue;
        };
        current.push(part);
        match tokio::fs::symlink_metadata(&current).await {
            Ok(metadata) if metadata.file_type().is_symlink() => {
                return Err(ToolError::SymlinkTraversal(current));
            }
            Ok(_) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => break,
            Err(source) => return Err(crate::error::io_error(&current, source)),
        }
    }
    Ok(())
}
