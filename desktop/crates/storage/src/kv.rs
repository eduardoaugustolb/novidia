use std::collections::BTreeMap;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use thiserror::Error;

#[derive(Debug, Error)]
pub enum KvError {
    #[error("invalid namespace: {0}")]
    InvalidNamespace(String),
    #[error("key is empty")]
    EmptyKey,
    #[error("io error: {0}")]
    Io(#[from] io::Error),
    #[error("json error: {0}")]
    Json(#[from] serde_json::Error),
    #[error("lock error: {0}")]
    Lock(String),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct KvEntry {
    pub value: Value,
    #[serde(default)]
    pub expires_at_ms: Option<u64>,
    pub updated_at_ms: u64,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct NamespaceData {
    entries: BTreeMap<String, KvEntry>,
}

pub struct KvStore {
    root: PathBuf,
}

impl KvStore {
    pub fn new(root: impl Into<PathBuf>) -> Result<Self, KvError> {
        let root = root.into();
        fs::create_dir_all(root.join("namespaces"))?;
        fs::create_dir_all(root.join("locks"))?;
        Ok(Self { root })
    }

    pub fn set(
        &self,
        namespace: &str,
        key: &str,
        value: Value,
        ttl: Option<Duration>,
    ) -> Result<(), KvError> {
        validate_namespace(namespace)?;
        if key.is_empty() {
            return Err(KvError::EmptyKey);
        }
        let expires_at_ms =
            ttl.map(|duration| now_ms().saturating_add(duration.as_millis() as u64));
        self.with_lock(namespace, |data| {
            let now = now_ms();
            data.entries.insert(
                key.to_owned(),
                KvEntry {
                    value,
                    expires_at_ms,
                    updated_at_ms: now,
                },
            );
        })
    }

    pub fn get(&self, namespace: &str, key: &str) -> Result<Option<Value>, KvError> {
        validate_namespace(namespace)?;
        if key.is_empty() {
            return Err(KvError::EmptyKey);
        }
        let mut expired = false;
        let result = self.with_lock(namespace, |data| {
            let entry = data.entries.get(key)?;
            if entry
                .expires_at_ms
                .is_some_and(|deadline| deadline <= now_ms())
            {
                expired = true;
                return None;
            }
            Some(entry.value.clone())
        });
        if expired {
            self.remove(namespace, key)?;
        }
        result
    }

    pub fn remove(&self, namespace: &str, key: &str) -> Result<bool, KvError> {
        validate_namespace(namespace)?;
        let mut removed = false;
        self.with_lock(namespace, |data| {
            removed = data.entries.remove(key).is_some();
        })?;
        Ok(removed)
    }

    pub fn list_prefix(
        &self,
        namespace: &str,
        prefix: &str,
    ) -> Result<Vec<(String, Value)>, KvError> {
        validate_namespace(namespace)?;
        let mut expired = Vec::new();
        let values = self.with_lock(namespace, |data| {
            let now = now_ms();
            data.entries
                .iter()
                .filter_map(|(key, entry)| {
                    if entry.expires_at_ms.is_some_and(|deadline| deadline <= now) {
                        expired.push(key.clone());
                        None
                    } else if key.starts_with(prefix) {
                        Some((key.clone(), entry.value.clone()))
                    } else {
                        None
                    }
                })
                .collect()
        })?;
        if !expired.is_empty() {
            self.with_lock(namespace, |data| {
                for key in expired {
                    data.entries.remove(&key);
                }
            })?;
        }
        Ok(values)
    }

    pub fn clear(&self, namespace: &str) -> Result<usize, KvError> {
        validate_namespace(namespace)?;
        let mut count = 0;
        self.with_lock(namespace, |data| {
            count = data.entries.len();
            data.entries.clear();
        })?;
        Ok(count)
    }

    pub fn flush(&self, namespace: &str) -> Result<(), KvError> {
        validate_namespace(namespace)?;
        let path = self.data_path(namespace);
        if path.exists() {
            File::open(path)?.sync_all()?;
        }
        Ok(())
    }

    fn data_path(&self, namespace: &str) -> PathBuf {
        self.root
            .join("namespaces")
            .join(format!("{namespace}.json"))
    }

    fn lock_path(&self, namespace: &str) -> PathBuf {
        self.root.join("locks").join(format!("{namespace}.lock"))
    }

    fn with_lock<T>(
        &self,
        namespace: &str,
        mutate: impl FnOnce(&mut NamespaceData) -> T,
    ) -> Result<T, KvError> {
        let lock = OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(self.lock_path(namespace))?;
        fs2::FileExt::lock_exclusive(&lock).map_err(|error| KvError::Lock(error.to_string()))?;
        let result = (|| {
            let mut data = self.read_data(namespace)?;
            let output = mutate(&mut data);
            self.write_data(namespace, &data)?;
            Ok(output)
        })();
        let _ = fs2::FileExt::unlock(&lock);
        result
    }

    fn read_data(&self, namespace: &str) -> Result<NamespaceData, KvError> {
        let path = self.data_path(namespace);
        if !path.exists() {
            return Ok(NamespaceData::default());
        }
        let bytes = fs::read(path)?;
        if bytes.is_empty() {
            return Ok(NamespaceData::default());
        }
        Ok(serde_json::from_slice(&bytes)?)
    }

    fn write_data(&self, namespace: &str, data: &NamespaceData) -> Result<(), KvError> {
        Ok(atomic_write(
            &self.data_path(namespace),
            &serde_json::to_vec_pretty(data)?,
        )?)
    }
}

pub(crate) fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as u64)
        .unwrap_or(0)
}

pub(crate) fn atomic_write(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let parent = path.parent().unwrap_or(Path::new("."));
    fs::create_dir_all(parent)?;
    let temporary = parent.join(format!(
        ".{}.{}.tmp",
        path.file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("data"),
        uuid::Uuid::new_v4()
    ));
    let result = (|| {
        let mut file = OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(&temporary)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        fs::rename(&temporary, path)?;
        File::open(parent)?.sync_all()?;
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    result
}

fn validate_namespace(namespace: &str) -> Result<(), KvError> {
    let valid = !namespace.is_empty()
        && namespace.bytes().all(|byte| {
            byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_' || byte == b'-'
        });
    if valid {
        Ok(())
    } else {
        Err(KvError::InvalidNamespace(namespace.to_owned()))
    }
}
