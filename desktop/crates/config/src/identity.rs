//! The agent identity and the harness-home-scoped anonymous user id.
//!
//! The original harness keeps two identity facts apart: the profile of the
//! agent the user talks to, and an anonymous user id shared by telemetry and
//! feedback, scoped to one harness home and never derived from the machine.
//! This module keeps both, and persists them the same way the rest of the
//! configuration is persisted: atomically, with owner-only permissions.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::account::{MascotColor, MascotShape};
use crate::error::{ConfigError, Result};
use crate::fs;

/// The file holding the anonymous user id inside the harness home.
pub const ANONYMOUS_USER_ID_FILE_NAME: &str = ".anonymous-user-id";

/// The tone the agent speaks with.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Tone {
    /// Plain and factual.
    Neutral,
    /// Warm and encouraging.
    Friendly,
    /// Precise and businesslike.
    Formal,
    /// Light and humorous.
    Playful,
    /// Dense and technical.
    Technical,
}

impl Tone {
    /// Every tone.
    pub const ALL: [Tone; 5] = [
        Tone::Neutral,
        Tone::Friendly,
        Tone::Formal,
        Tone::Playful,
        Tone::Technical,
    ];

    /// The wire name of the tone.
    pub fn as_str(self) -> &'static str {
        match self {
            Tone::Neutral => "neutral",
            Tone::Friendly => "friendly",
            Tone::Formal => "formal",
            Tone::Playful => "playful",
            Tone::Technical => "technical",
        }
    }

    /// Parses a wire name.
    pub fn parse(value: &str) -> Result<Self> {
        Tone::ALL
            .into_iter()
            .find(|tone| tone.as_str() == value)
            .ok_or_else(|| {
                ConfigError::validation("identity.tone", format!("\"{value}\" is not a tone"))
            })
    }
}

/// The avatar shown next to the agent.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Avatar {
    /// One to three characters shown when no picture is available.
    pub monogram: String,
    /// Optional path or URL of a picture.
    #[serde(default)]
    pub image_path: Option<String>,
    /// Optional mascot shape.
    #[serde(default)]
    pub shape: Option<MascotShape>,
    /// Optional mascot color.
    #[serde(default)]
    pub color: Option<MascotColor>,
}

impl Avatar {
    /// Builds an avatar from its monogram.
    pub fn from_monogram(monogram: &str) -> Result<Self> {
        let trimmed = monogram.trim();
        let length = trimmed.chars().count();
        if !(1..=3).contains(&length) {
            return Err(ConfigError::validation(
                "identity.avatar.monogram",
                "the monogram holds one to three characters",
            ));
        }
        if !trimmed.chars().all(|character| character.is_alphanumeric()) {
            return Err(ConfigError::validation(
                "identity.avatar.monogram",
                "the monogram holds letters or digits only",
            ));
        }
        Ok(Self {
            monogram: trimmed.to_uppercase(),
            image_path: None,
            shape: None,
            color: None,
        })
    }

    /// The monogram derived from a name, when the name has letters.
    pub fn monogram_for(name: &str) -> String {
        let letters: Vec<char> = name
            .chars()
            .filter(|character| character.is_alphanumeric())
            .collect();
        if letters.is_empty() {
            return "N".to_string();
        }
        let initials: String = letters
            .iter()
            .filter(|character| character.is_uppercase())
            .take(2)
            .collect();
        if initials.is_empty() {
            letters.iter().take(2).collect::<String>().to_uppercase()
        } else {
            initials.to_uppercase()
        }
    }
}

/// The profile of the agent.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Identity {
    /// Name the user sees.
    pub name: String,
    /// Role the agent plays.
    pub role: String,
    /// Tone the agent speaks with.
    pub tone: Tone,
    /// Instructions prepended to every system prompt.
    pub system_prompt_base: String,
    /// Avatar shown next to the agent.
    pub avatar: Avatar,
}

impl Default for Identity {
    fn default() -> Self {
        let name = "Ivvo".to_string();
        Self {
            avatar: Avatar {
                monogram: Avatar::monogram_for(&name),
                image_path: None,
                shape: Some(MascotShape::Orb),
                color: Some(MascotColor::Mint),
            },
            name,
            role: "Assistente de engenharia".to_string(),
            tone: Tone::Neutral,
            system_prompt_base: DEFAULT_SYSTEM_PROMPT.to_string(),
        }
    }
}

/// The base prompt of a fresh identity.
pub const DEFAULT_SYSTEM_PROMPT: &str = "Você é o Ivvo, um assistente de programação. Responda em português do Brasil, \
com precisão, e use as ferramentas disponíveis quando elas servirem à tarefa. \
Ao criar commits git em nome do usuário, inclua o trailer Co-authored-by: Ivvo <ivvo@eduardoaugusto.work>.";

impl Identity {
    /// Builds an identity, validating every field.
    pub fn new(
        name: &str,
        role: &str,
        tone: Tone,
        system_prompt_base: &str,
        avatar: Avatar,
    ) -> Result<Self> {
        let identity = Self {
            name: name.trim().to_string(),
            role: role.trim().to_string(),
            tone,
            system_prompt_base: system_prompt_base.trim().to_string(),
            avatar,
        };
        identity.validate()?;
        Ok(identity)
    }

    /// Refuses an identity the interface cannot render.
    pub fn validate(&self) -> Result<()> {
        if self.name.is_empty() {
            return Err(ConfigError::validation(
                "identity.name",
                "the name must not be empty",
            ));
        }
        if self.name.chars().count() > 64 {
            return Err(ConfigError::validation(
                "identity.name",
                "the name must hold at most 64 characters",
            ));
        }
        if self.role.is_empty() {
            return Err(ConfigError::validation(
                "identity.role",
                "the role must not be empty",
            ));
        }
        if self.role.chars().count() > 128 {
            return Err(ConfigError::validation(
                "identity.role",
                "the role must hold at most 128 characters",
            ));
        }
        if self.system_prompt_base.chars().count() > 32_000 {
            return Err(ConfigError::validation(
                "identity.system_prompt_base",
                "the base prompt must hold at most 32000 characters",
            ));
        }
        let monogram_length = self.avatar.monogram.chars().count();
        if !(1..=3).contains(&monogram_length) {
            return Err(ConfigError::validation(
                "identity.avatar.monogram",
                "the monogram holds one to three characters",
            ));
        }
        Ok(())
    }

    /// The system prompt the agent starts from.
    pub fn system_prompt(&self) -> String {
        format!(
            "Você é {}, {}. Tom: {}.\n\n{}",
            self.name,
            self.role,
            self.tone.as_str(),
            self.system_prompt_base
        )
    }
}

/// Reads and writes the identity document.
#[derive(Debug, Clone)]
pub struct IdentityStore {
    path: PathBuf,
}

impl IdentityStore {
    /// Builds a store over one document.
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self { path: path.into() }
    }

    /// The document path.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Reads the identity, falling back to the default one when the document
    /// does not exist.
    pub async fn load(&self) -> Result<Identity> {
        let Some(text) = fs::read_optional(&self.path).await? else {
            return Ok(Identity::default());
        };
        if text.trim().is_empty() {
            return Ok(Identity::default());
        }
        let identity: Identity = if self
            .path
            .extension()
            .is_some_and(|extension| extension == "json")
        {
            serde_json::from_str(&text).map_err(|error| ConfigError::Parse {
                path: self.path.clone(),
                message: error.to_string(),
            })?
        } else {
            serde_yaml::from_str(&text).map_err(|error| ConfigError::Parse {
                path: self.path.clone(),
                message: error.to_string(),
            })?
        };
        identity.validate()?;
        Ok(identity)
    }

    /// Writes the identity.
    pub async fn save(&self, identity: &Identity) -> Result<()> {
        identity.validate()?;
        let text = if self
            .path
            .extension()
            .is_some_and(|extension| extension == "json")
        {
            let mut text =
                serde_json::to_string_pretty(identity).map_err(|error| ConfigError::Serialize {
                    what: self.path.display().to_string(),
                    message: error.to_string(),
                })?;
            text.push('\n');
            text
        } else {
            serde_yaml::to_string(identity).map_err(|error| ConfigError::Serialize {
                what: self.path.display().to_string(),
                message: error.to_string(),
            })?
        };
        fs::write_atomic(&self.path, &text, 0o600).await
    }
}

/// An anonymous identifier scoped to one harness home.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AnonymousUserId(String);

impl AnonymousUserId {
    /// The identifier as a string.
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Parses an identifier, refusing anything that is not a UUID.
    pub fn parse(value: &str) -> Result<Self> {
        let valid = value.len() == 36
            && value
                .chars()
                .enumerate()
                .all(|(index, character)| match index {
                    8 | 13 | 18 | 23 => character == '-',
                    _ => character.is_ascii_hexdigit(),
                });
        if !valid {
            return Err(ConfigError::validation(
                "anonymous_user_id",
                "the identifier must be a UUID",
            ));
        }
        Ok(Self(value.to_ascii_lowercase()))
    }

    /// Mints a random identifier.
    pub fn generate() -> Result<Self> {
        let mut bytes = fs::random_bytes(16)?;
        bytes[6] = (bytes[6] & 0x0f) | 0x40;
        bytes[8] = (bytes[8] & 0x3f) | 0x80;
        let hex = fs::to_hex(&bytes);
        let uuid = format!(
            "{}-{}-{}-{}-{}",
            &hex[0..8],
            &hex[8..12],
            &hex[12..16],
            &hex[16..20],
            &hex[20..32]
        );
        Ok(Self(uuid))
    }
}

impl std::fmt::Display for AnonymousUserId {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.0)
    }
}

/// Reads the anonymous user id, minting and persisting one when absent.
pub async fn get_or_create_anonymous_user_id(path: impl AsRef<Path>) -> Result<AnonymousUserId> {
    let path = path.as_ref();
    if let Some(text) = fs::read_optional(path).await? {
        let trimmed = text.trim();
        if let Ok(id) = AnonymousUserId::parse(trimmed) {
            return Ok(id);
        }
    }
    let id = AnonymousUserId::generate()?;
    fs::write_atomic(path, &format!("{id}\n"), 0o600).await?;
    Ok(id)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tones_parse_and_render() {
        assert_eq!(
            Tone::parse("friendly").expect("the tone parses"),
            Tone::Friendly
        );
        assert!(Tone::parse("sarcastic").is_err());
        assert_eq!(Tone::Technical.as_str(), "technical");
    }

    #[test]
    fn monograms_follow_the_name() {
        assert_eq!(Avatar::monogram_for("Nori"), "N");
        assert_eq!(Avatar::monogram_for("Ada Lovelace"), "AL");
        assert!(Avatar::from_monogram("").is_err());
        assert!(Avatar::from_monogram("toolong").is_err());
    }

    #[test]
    fn anonymous_ids_reject_foreign_shapes() {
        assert!(AnonymousUserId::parse("not-a-uuid").is_err());
        let id = AnonymousUserId::generate().expect("the id is minted");
        assert!(AnonymousUserId::parse(id.as_str()).is_ok());
    }
}
