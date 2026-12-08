use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use thiserror::Error;
use tokio::io::AsyncWriteExt;

#[derive(Debug, Error)]
pub enum SpillError {
    #[error("failed to access spill storage: {0}")]
    Io(#[source] std::io::Error),
    #[error("spill artifact does not exist: {0}")]
    NotFound(PathBuf),
    #[error("spill artifact has expired: {0}")]
    Expired(PathBuf),
    #[error("spill artifact failed hash verification")]
    HashMismatch,
    #[error("invalid spill configuration: {0}")]
    Configuration(String),
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SpillRef {
    pub locator: PathBuf,
    pub hash: String,
    pub bytes: u64,
    pub expires_at: SystemTime,
    pub retrieval_hint: String,
}

#[derive(Clone, Debug)]
pub struct SpillStoreConfig {
    pub root: PathBuf,
    pub ttl: Duration,
}

impl Default for SpillStoreConfig {
    fn default() -> Self {
        let base = dirs::cache_dir().unwrap_or_else(std::env::temp_dir);
        Self {
            root: base.join("novidia").join("spills"),
            ttl: Duration::from_secs(24 * 60 * 60),
        }
    }
}

#[derive(Clone)]
pub struct SpillStore {
    root: PathBuf,
    ttl: Duration,
}

impl SpillStore {
    pub fn new(config: SpillStoreConfig) -> Self {
        Self {
            root: config.root,
            ttl: config.ttl,
        }
    }

    pub fn with_root(root: impl Into<PathBuf>) -> Self {
        Self {
            root: root.into(),
            ttl: Duration::from_secs(24 * 60 * 60),
        }
    }

    pub fn with_ttl(mut self, ttl: Duration) -> Self {
        self.ttl = ttl;
        self
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub async fn spill_text(
        &self,
        suggested_name: &str,
        content: &str,
    ) -> Result<SpillRef, SpillError> {
        if self.ttl.is_zero() {
            return Err(SpillError::Configuration(
                "TTL must be greater than zero".into(),
            ));
        }
        tokio::fs::create_dir_all(&self.root)
            .await
            .map_err(SpillError::Io)?;
        let hash = hex::encode(Sha256::digest(content.as_bytes()));
        let extension = Path::new(suggested_name)
            .extension()
            .and_then(|v| v.to_str())
            .unwrap_or("txt");
        let filename = format!("{}.{extension}", uuid::Uuid::new_v4());
        let path = self.root.join(filename);
        let mut file = tokio::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
            .await
            .map_err(SpillError::Io)?;
        file.write_all(content.as_bytes())
            .await
            .map_err(SpillError::Io)?;
        file.sync_all().await.map_err(SpillError::Io)?;
        drop(file);
        Ok(SpillRef {
            locator: path,
            hash,
            bytes: content.len() as u64,
            expires_at: SystemTime::now() + self.ttl,
            retrieval_hint: "Read the file with bounded offset/limit or grep it to search the complete artifact.".into(),
        })
    }

    pub async fn read(&self, reference: &SpillRef) -> Result<String, SpillError> {
        self.ensure_live(reference).await?;
        let bytes = tokio::fs::read(&reference.locator)
            .await
            .map_err(SpillError::Io)?;
        let hash = hex::encode(Sha256::digest(&bytes));
        if hash != reference.hash {
            return Err(SpillError::HashMismatch);
        }
        String::from_utf8(bytes).map_err(|error| {
            SpillError::Io(std::io::Error::new(std::io::ErrorKind::InvalidData, error))
        })
    }

    pub async fn ensure_live(&self, reference: &SpillRef) -> Result<(), SpillError> {
        if SystemTime::now() >= reference.expires_at {
            let _ = tokio::fs::remove_file(&reference.locator).await;
            return Err(SpillError::Expired(reference.locator.clone()));
        }
        if !tokio::fs::try_exists(&reference.locator)
            .await
            .map_err(SpillError::Io)?
        {
            return Err(SpillError::NotFound(reference.locator.clone()));
        }
        Ok(())
    }

    pub async fn remove(&self, reference: &SpillRef) -> Result<(), SpillError> {
        match tokio::fs::remove_file(&reference.locator).await {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(SpillError::Io(error)),
        }
    }

    pub async fn cleanup_expired(&self) -> Result<usize, SpillError> {
        let mut entries = tokio::fs::read_dir(&self.root)
            .await
            .map_err(SpillError::Io)?;
        let mut removed = 0;
        while let Some(entry) = entries.next_entry().await.map_err(SpillError::Io)? {
            let metadata = entry.metadata().await.map_err(SpillError::Io)?;
            if !metadata.is_file() {
                continue;
            }
            let modified = metadata.modified().map_err(SpillError::Io)?;
            let age = SystemTime::now()
                .duration_since(modified)
                .unwrap_or(Duration::ZERO);
            if age >= self.ttl && tokio::fs::remove_file(entry.path()).await.is_ok() {
                removed += 1;
            }
        }
        Ok(removed)
    }
}
