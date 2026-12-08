//! Credentials encrypted at rest.
//!
//! The original harness stored credentials in a YAML document with owner-only
//! permissions. This port keeps the addressing grammar of the original
//! (`<provider>/<service>`, the same shape as its `scope/id` credential keys)
//! but encrypts every secret with AES-256-GCM before it reaches the disk.
//!
//! The encryption key never lives in the credential document: it is a 32-byte
//! master key stored beside it in a `0600` file, and every record derives its
//! own key from that master and the record address. A stolen credential
//! document therefore reveals neither the secrets nor the ability to read
//! them without the master key.
//!
//! Nothing in this module logs secret material. Diagnostics carry the
//! credential address only, and the redacted view masks the secret.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use aes_gcm::aead::{Aead, KeyInit, Payload};
use aes_gcm::{Aes256Gcm, Nonce};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::error::{ConfigError, Result};
use crate::fs;

/// The document layout version written by this build.
pub const CREDENTIALS_VERSION: u32 = 1;

/// The length of the master key in bytes.
const MASTER_KEY_LENGTH: usize = 32;

/// The length of the AEAD nonce in bytes.
const NONCE_LENGTH: usize = 12;

/// The domain separator used while deriving a record key.
const KEY_DERIVATION_DOMAIN: &[u8] = b"novidia-credential-v1";

/// The address of one stored credential.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct CredentialKey {
    /// Owning provider, for instance `nvidia` or `deepseek`.
    pub provider: String,
    /// Provider-side service or route, for instance `default`.
    pub service: String,
}

impl CredentialKey {
    /// Builds a key, enforcing the `<provider>/<service>` grammar.
    pub fn new(provider: &str, service: &str) -> Result<Self> {
        for segment in [provider, service] {
            if !is_key_segment(segment) {
                return Err(ConfigError::InvalidCredentialKey {
                    value: format!("{provider}/{service}"),
                });
            }
        }
        Ok(Self {
            provider: provider.to_string(),
            service: service.to_string(),
        })
    }

    /// Parses a `<provider>/<service>` key.
    pub fn parse(value: &str) -> Result<Self> {
        let mut parts = value.split('/');
        let provider = parts.next().unwrap_or_default();
        let service = parts.next().unwrap_or_default();
        if parts.next().is_some() || provider.is_empty() || service.is_empty() {
            return Err(ConfigError::InvalidCredentialKey {
                value: value.to_string(),
            });
        }
        Self::new(provider, service)
    }

    /// The address in its `<provider>/<service>` form.
    pub fn as_str(&self) -> String {
        format!("{}/{}", self.provider, self.service)
    }
}

impl std::fmt::Display for CredentialKey {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.as_str())
    }
}

fn is_key_segment(segment: &str) -> bool {
    !segment.is_empty()
        && segment
            .chars()
            .next()
            .is_some_and(|first| first.is_ascii_lowercase())
        && segment.chars().all(|character| {
            character.is_ascii_lowercase() || character.is_ascii_digit() || character == '-'
        })
}

/// Facts about one credential that are safe to show in an interface.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CredentialInfo {
    /// Whether a secret is stored.
    pub configured: bool,
    /// Where the secret comes from.
    pub source: &'static str,
    /// Whether the store accepts a write for this key.
    pub writable: bool,
    /// A masked preview of the stored secret, when one exists.
    pub masked: Option<String>,
}

/// One encrypted record as stored on disk.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct EncryptedRecord {
    nonce: String,
    ciphertext: String,
}

/// The credential document.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct CredentialDocument {
    version: u32,
    records: BTreeMap<String, EncryptedRecord>,
}

/// The encrypted credential store.
#[derive(Debug)]
pub struct CredentialStore {
    path: PathBuf,
    master_key_path: PathBuf,
    master_key: Vec<u8>,
    records: BTreeMap<String, EncryptedRecord>,
}

impl CredentialStore {
    /// Opens the store, creating the master key when it is absent.
    pub async fn open(
        path: impl Into<PathBuf>,
        master_key_path: impl Into<PathBuf>,
    ) -> Result<Self> {
        let path = path.into();
        let master_key_path = master_key_path.into();
        let master_key = load_or_create_master_key(&master_key_path).await?;
        let records = match fs::read_optional(&path).await? {
            Some(text) if !text.trim().is_empty() => {
                let document: CredentialDocument =
                    serde_json::from_str(&text).map_err(|error| ConfigError::Parse {
                        path: path.clone(),
                        message: error.to_string(),
                    })?;
                if document.version != CREDENTIALS_VERSION {
                    return Err(ConfigError::Parse {
                        path: path.clone(),
                        message: format!(
                            "the document declares version {} while this build reads version {CREDENTIALS_VERSION}",
                            document.version
                        ),
                    });
                }
                document.records
            }
            _ => BTreeMap::new(),
        };
        Ok(Self {
            path,
            master_key_path,
            master_key,
            records,
        })
    }

    /// The document holding the encrypted records.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// The file holding the master key.
    pub fn master_key_path(&self) -> &Path {
        &self.master_key_path
    }

    /// Stores one secret, replacing any previous value.
    pub async fn set(&mut self, key: &CredentialKey, secret: &str) -> Result<()> {
        if secret.is_empty() {
            return Err(ConfigError::validation(
                key.as_str(),
                "an empty secret cannot be stored; remove the credential instead",
            ));
        }
        let nonce = fs::random_bytes(NONCE_LENGTH)?;
        let cipher = self.cipher_for(key)?;
        let ciphertext = cipher
            .encrypt(
                Nonce::from_slice(&nonce),
                Payload {
                    msg: secret.as_bytes(),
                    aad: key.as_str().as_bytes(),
                },
            )
            .map_err(|_| ConfigError::Crypto {
                message: format!("the secret for \"{key}\" could not be encrypted"),
            })?;
        self.records.insert(
            key.as_str(),
            EncryptedRecord {
                nonce: fs::to_hex(&nonce),
                ciphertext: fs::to_hex(&ciphertext),
            },
        );
        self.persist().await
    }

    /// Reads one secret.
    pub fn get(&self, key: &CredentialKey) -> Result<Option<String>> {
        let Some(record) = self.records.get(&key.as_str()) else {
            return Ok(None);
        };
        let nonce = fs::from_hex(&record.nonce).map_err(|message| ConfigError::Crypto {
            message: format!("the nonce of \"{key}\" is malformed: {message}"),
        })?;
        if nonce.len() != NONCE_LENGTH {
            return Err(ConfigError::Crypto {
                message: format!("the nonce of \"{key}\" has the wrong length"),
            });
        }
        let ciphertext =
            fs::from_hex(&record.ciphertext).map_err(|message| ConfigError::Crypto {
                message: format!("the ciphertext of \"{key}\" is malformed: {message}"),
            })?;
        let cipher = self.cipher_for(key)?;
        let plaintext = cipher
            .decrypt(
                Nonce::from_slice(&nonce),
                Payload {
                    msg: &ciphertext,
                    aad: key.as_str().as_bytes(),
                },
            )
            .map_err(|_| ConfigError::Crypto {
                message: format!("the secret for \"{key}\" could not be decrypted"),
            })?;
        let secret = String::from_utf8(plaintext).map_err(|_| ConfigError::Crypto {
            message: format!("the secret for \"{key}\" is not valid UTF-8"),
        })?;
        Ok(Some(secret))
    }

    /// Removes one secret, reporting whether one was stored.
    pub async fn unset(&mut self, key: &CredentialKey) -> Result<bool> {
        let removed = self.records.remove(&key.as_str()).is_some();
        if removed {
            self.persist().await?;
            tracing::debug!(credential = %key, "credential removed");
        }
        Ok(removed)
    }

    /// Describes one credential without exposing its value.
    pub fn describe(&self, key: &CredentialKey) -> CredentialInfo {
        match self.records.get(&key.as_str()) {
            Some(_) => CredentialInfo {
                configured: true,
                source: "file",
                writable: true,
                masked: self.redacted(key),
            },
            None => CredentialInfo {
                configured: false,
                source: "file",
                writable: true,
                masked: None,
            },
        }
    }

    /// The masked preview of one credential, when one is stored.
    pub fn redacted(&self, key: &CredentialKey) -> Option<String> {
        self.get(key)
            .ok()
            .flatten()
            .map(|secret| mask_secret(&secret))
    }

    /// Every stored credential address.
    pub fn keys(&self) -> Vec<CredentialKey> {
        self.records
            .keys()
            .filter_map(|raw| CredentialKey::parse(raw).ok())
            .collect()
    }

    /// Whether the store holds a secret for one key.
    pub fn contains(&self, key: &CredentialKey) -> bool {
        self.records.contains_key(&key.as_str())
    }

    fn cipher_for(&self, key: &CredentialKey) -> Result<Aes256Gcm> {
        let mut hasher = Sha256::new();
        hasher.update(KEY_DERIVATION_DOMAIN);
        hasher.update(self.master_key.as_slice());
        hasher.update(key.as_str().as_bytes());
        let derived = hasher.finalize();
        let bytes: [u8; 32] = derived.into();
        Aes256Gcm::new_from_slice(&bytes).map_err(|_| ConfigError::Crypto {
            message: format!("the record key for \"{key}\" could not be built"),
        })
    }

    async fn persist(&self) -> Result<()> {
        let document = CredentialDocument {
            version: CREDENTIALS_VERSION,
            records: self.records.clone(),
        };
        let text =
            serde_json::to_string_pretty(&document).map_err(|error| ConfigError::Serialize {
                what: self.path.display().to_string(),
                message: error.to_string(),
            })?;
        fs::write_atomic(&self.path, &text, 0o600).await
    }
}

/// Masks a secret for display, keeping the provider prefix and the last four
/// characters when at least eight characters stay hidden.
pub fn mask_secret(secret: &str) -> String {
    let characters: Vec<char> = secret.chars().collect();
    let provider_end = characters
        .iter()
        .position(|character| *character == '-' || *character == '_')
        .map(|index| index + 1)
        .unwrap_or(0);
    let hidden = characters.len().saturating_sub(provider_end + 5 + 4);
    if hidden < 8 {
        return "•".repeat(characters.len());
    }
    let head: String = characters.iter().take(provider_end + 5).collect::<String>();
    let tail: String = characters
        .iter()
        .skip(characters.len() - 4)
        .collect::<String>();
    format!("{head}{}{tail}", "•".repeat(hidden))
}

/// Reads the master key, creating it with owner-only permissions when absent.
async fn load_or_create_master_key(path: &Path) -> Result<Vec<u8>> {
    if let Some(text) = fs::read_optional(path).await? {
        let bytes = fs::from_hex(text.trim()).map_err(|message| ConfigError::Crypto {
            message: format!(
                "the master key at {} is malformed: {message}",
                path.display()
            ),
        })?;
        if bytes.len() != MASTER_KEY_LENGTH {
            return Err(ConfigError::Crypto {
                message: format!(
                    "the master key at {} must hold {MASTER_KEY_LENGTH} bytes",
                    path.display()
                ),
            });
        }
        return Ok(bytes);
    }
    let key = fs::random_bytes(MASTER_KEY_LENGTH)?;
    fs::write_atomic(path, &format!("{}\n", fs::to_hex(&key)), 0o600).await?;
    Ok(key)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_enforce_the_address_grammar() {
        assert!(CredentialKey::parse("nvidia/default").is_ok());
        assert!(CredentialKey::parse("nvidia").is_err());
        assert!(CredentialKey::parse("nvidia/default/extra").is_err());
        assert!(CredentialKey::parse("NVIDIA/default").is_err());
        assert_eq!(
            CredentialKey::new("deepseek", "account-platform")
                .expect("the key is valid")
                .as_str(),
            "deepseek/account-platform"
        );
    }

    #[test]
    fn masking_hides_the_secret_body() {
        let masked = mask_secret("nvapi-abcdefghijklmnopqrstuvwxyz");
        assert!(!masked.contains("ghijklmnop"));
        assert!(masked.ends_with("wxyz"));
        assert_eq!(mask_secret("short"), "•••••");
    }
}
