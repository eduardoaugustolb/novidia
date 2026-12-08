use std::collections::BTreeSet;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use thiserror::Error;

use crate::kv::{atomic_write, now_ms};

#[derive(Debug, Error)]
pub enum BlobError {
    #[error("io error: {0}")]
    Io(#[from] io::Error),
    #[error("json error: {0}")]
    Json(#[from] serde_json::Error),
    #[error("invalid asset id: {0}")]
    InvalidAssetId(String),
    #[error("asset not found: {0}")]
    AssetNotFound(String),
    #[error("blob not found: {0}")]
    BlobNotFound(String),
    #[error("blob size {size} exceeds maximum {max}")]
    BlobTooLarge { size: usize, max: usize },
    #[error("asset already exists: {0}")]
    DuplicateAsset(String),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BlobInfo {
    pub hash: String,
    pub size: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Asset {
    pub id: String,
    pub hash: String,
    pub size: u64,
    pub created_at_ms: u64,
}

pub struct BlobStore {
    root: PathBuf,
    max_size: usize,
}

impl BlobStore {
    pub fn new(root: impl Into<PathBuf>) -> Result<Self, BlobError> {
        Self::with_max_size(root, usize::MAX)
    }

    pub fn with_max_size(root: impl Into<PathBuf>, max_size: usize) -> Result<Self, BlobError> {
        let root = root.into();
        fs::create_dir_all(root.join("objects"))?;
        Ok(Self { root, max_size })
    }

    pub fn put(&self, bytes: &[u8]) -> Result<BlobInfo, BlobError> {
        if bytes.len() > self.max_size {
            return Err(BlobError::BlobTooLarge {
                size: bytes.len(),
                max: self.max_size,
            });
        }
        let hash = hex::encode(Sha256::digest(bytes));
        let path = self.object_path(&hash);
        if !path.exists() {
            fs::create_dir_all(path.parent().unwrap_or(Path::new(".")))?;
            atomic_write(&path, bytes)?;
        }
        Ok(BlobInfo {
            hash,
            size: bytes.len() as u64,
        })
    }

    pub fn get(&self, hash: &str) -> Result<Vec<u8>, BlobError> {
        let path = self.object_path(hash);
        if !path.exists() {
            return Err(BlobError::BlobNotFound(hash.to_owned()));
        }
        Ok(fs::read(path)?)
    }

    pub fn contains(&self, hash: &str) -> bool {
        self.object_path(hash).exists()
    }

    pub fn delete(&self, hash: &str) -> Result<(), BlobError> {
        let path = self.object_path(hash);
        if path.exists() {
            fs::remove_file(path)?;
        }
        Ok(())
    }

    pub fn remove_orphans(&self, referenced: &BTreeSet<String>) -> Result<usize, BlobError> {
        let objects = self.root.join("objects");
        let mut removed = 0;
        for entry in fs::read_dir(objects)? {
            let entry = entry?;
            let Some(hash) = entry.file_name().to_str().map(str::to_owned) else {
                continue;
            };
            if !referenced.contains(&hash) {
                fs::remove_file(entry.path())?;
                removed += 1;
            }
        }
        Ok(removed)
    }

    fn object_path(&self, hash: &str) -> PathBuf {
        self.root.join("objects").join(hash)
    }
}

pub struct AssetStore {
    root: PathBuf,
    blobs: BlobStore,
}

impl AssetStore {
    pub fn new(root: impl Into<PathBuf>) -> Result<Self, BlobError> {
        let root = root.into();
        fs::create_dir_all(root.join("assets"))?;
        fs::create_dir_all(root.join("contents"))?;
        let blobs = BlobStore::new(root.join("blobs"))?;
        Ok(Self { root, blobs })
    }

    pub fn put(&self, id: &str, bytes: &[u8]) -> Result<Asset, BlobError> {
        validate_asset_id(id)?;
        let blob = self.blobs.put(bytes)?;
        let asset = Asset {
            id: id.to_owned(),
            hash: blob.hash,
            size: blob.size,
            created_at_ms: now_ms(),
        };
        self.write_asset(&asset)?;
        Ok(asset)
    }

    pub fn get(&self, id: &str) -> Result<Asset, BlobError> {
        let path = self.asset_path(id);
        if !path.exists() {
            return Err(BlobError::AssetNotFound(id.to_owned()));
        }
        Ok(serde_json::from_slice(&fs::read(path)?)?)
    }

    pub fn read(&self, id: &str) -> Result<Vec<u8>, BlobError> {
        let asset = self.get(id)?;
        self.blobs.get(&asset.hash)
    }

    pub fn delete(&self, id: &str) -> Result<(), BlobError> {
        let path = self.asset_path(id);
        if !path.exists() {
            return Err(BlobError::AssetNotFound(id.to_owned()));
        }
        fs::remove_file(path)?;
        Ok(())
    }

    pub fn remove_orphans(&self) -> Result<usize, BlobError> {
        let mut referenced = BTreeSet::new();
        for entry in fs::read_dir(self.root.join("assets"))? {
            let entry = entry?;
            if entry.path().extension().and_then(|ext| ext.to_str()) == Some("json") {
                let asset: Asset = serde_json::from_slice(&fs::read(entry.path())?)?;
                referenced.insert(asset.hash);
            }
        }
        self.blobs.remove_orphans(&referenced)
    }

    pub fn blob_store(&self) -> &BlobStore {
        &self.blobs
    }

    fn write_asset(&self, asset: &Asset) -> Result<(), BlobError> {
        atomic_write(
            &self.asset_path(&asset.id),
            &serde_json::to_vec_pretty(asset)?,
        )?;
        Ok(())
    }

    fn asset_path(&self, id: &str) -> PathBuf {
        self.root.join("assets").join(format!("{id}.json"))
    }
}

fn validate_asset_id(id: &str) -> Result<(), BlobError> {
    let valid = !id.is_empty()
        && id.bytes().all(|byte| {
            byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-' || byte == b'.'
        });
    if valid {
        Ok(())
    } else {
        Err(BlobError::InvalidAssetId(id.to_owned()))
    }
}
