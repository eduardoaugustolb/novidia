//! Filesystem helpers shared by the configuration surfaces.
//!
//! Every durable write goes through [`write_atomic`]: the payload lands in a
//! temporary file inside the destination directory, is flushed to disk, gets
//! its final permissions, and only then replaces the destination with a
//! rename. A crash therefore leaves either the previous document or the new
//! one, never a half-written file.

use std::path::{Path, PathBuf};

use tokio::io::AsyncWriteExt;

use crate::error::{ConfigError, Result};

/// Reads a file, returning `None` when it does not exist.
pub async fn read_optional(path: &Path) -> Result<Option<String>> {
    match tokio::fs::read_to_string(path).await {
        Ok(text) => Ok(Some(text)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(ConfigError::io(path, error)),
    }
}

/// Creates a directory (and its parents) with restrictive permissions.
pub async fn ensure_dir(path: &Path) -> Result<()> {
    if let Err(error) = tokio::fs::create_dir_all(path).await {
        return Err(ConfigError::io(path, error));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if let Err(error) =
            tokio::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700)).await
        {
            return Err(ConfigError::io(path, error));
        }
    }
    Ok(())
}

/// Writes `contents` to `path` atomically, creating the parent directory.
///
/// `mode` carries the POSIX permission bits of the final file (ignored on
/// platforms without POSIX modes).
pub async fn write_atomic(path: &Path, contents: &str, mode: u32) -> Result<()> {
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    ensure_dir(parent).await?;

    let temporary = temporary_path(path);
    let mut file = match tokio::fs::File::create(&temporary).await {
        Ok(file) => file,
        Err(error) => return Err(ConfigError::io(&temporary, error)),
    };
    if let Err(error) = file.write_all(contents.as_bytes()).await {
        let _ = tokio::fs::remove_file(&temporary).await;
        return Err(ConfigError::io(&temporary, error));
    }
    if let Err(error) = file.flush().await {
        let _ = tokio::fs::remove_file(&temporary).await;
        return Err(ConfigError::io(&temporary, error));
    }
    if let Err(error) = file.sync_all().await {
        let _ = tokio::fs::remove_file(&temporary).await;
        return Err(ConfigError::io(&temporary, error));
    }
    drop(file);

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if let Err(error) =
            tokio::fs::set_permissions(&temporary, std::fs::Permissions::from_mode(mode)).await
        {
            let _ = tokio::fs::remove_file(&temporary).await;
            return Err(ConfigError::io(&temporary, error));
        }
    }
    #[cfg(not(unix))]
    let _ = mode;

    if let Err(error) = tokio::fs::rename(&temporary, path).await {
        let _ = tokio::fs::remove_file(&temporary).await;
        return Err(ConfigError::io(path, error));
    }
    sync_directory(parent).await;
    Ok(())
}

/// Best-effort directory fsync so the rename itself survives a crash.
async fn sync_directory(path: &Path) {
    #[cfg(unix)]
    {
        if let Ok(dir) = tokio::fs::File::open(path).await {
            let _ = dir.sync_all().await;
        }
    }
    #[cfg(not(unix))]
    let _ = path;
}

/// Builds a collision-resistant temporary path next to the destination.
fn temporary_path(path: &Path) -> PathBuf {
    let mut suffix = [0u8; 8];
    let filled = getrandom::fill(&mut suffix).is_ok();
    let name = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| "novidia-config".to_string());
    let unique = if filled {
        suffix
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>()
    } else {
        format!("{}-{}", std::process::id(), path.as_os_str().len())
    };
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    parent.join(format!(".{name}.{unique}.tmp"))
}

/// Encodes bytes as lowercase hexadecimal.
pub fn to_hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        out.push_str(&format!("{byte:02x}"));
    }
    out
}

/// Decodes lowercase or uppercase hexadecimal into bytes.
pub fn from_hex(text: &str) -> std::result::Result<Vec<u8>, String> {
    if text.len() % 2 != 0 {
        return Err("hexadecimal string has an odd length".to_string());
    }
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(text.len() / 2);
    for pair in bytes.chunks(2) {
        let high = hex_value(pair[0])?;
        let low = hex_value(pair[1])?;
        out.push((high << 4) | low);
    }
    Ok(out)
}

fn hex_value(byte: u8) -> std::result::Result<u8, String> {
    match byte {
        b'0'..=b'9' => Ok(byte - b'0'),
        b'a'..=b'f' => Ok(byte - b'a' + 10),
        b'A'..=b'F' => Ok(byte - b'A' + 10),
        _ => Err("hexadecimal string contains a non-hexadecimal character".to_string()),
    }
}

/// Fills a buffer with cryptographically secure random bytes.
pub fn random_bytes(length: usize) -> Result<Vec<u8>> {
    let mut buffer = vec![0u8; length];
    getrandom::fill(&mut buffer).map_err(|error| ConfigError::Crypto {
        message: format!("the operating system random source failed: {error}"),
    })?;
    Ok(buffer)
}
