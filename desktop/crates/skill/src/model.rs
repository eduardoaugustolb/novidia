use std::collections::BTreeMap;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::error::{Result, SkillError};

/// Scope that contributed a skill to the catalog.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum SkillScope {
    /// `$DSH_HOME/skills` (or `~/.dsh/skills`).
    Global,
    /// `<project>/.dsh/skills`.
    Project,
    /// An explicitly configured skill directory.
    Explicit,
    /// A provider-specific scope.
    Other(String),
}

impl SkillScope {
    /// Stable label used in catalog entries and logs.
    pub fn as_str(&self) -> &str {
        match self {
            Self::Global => "global",
            Self::Project => "project",
            Self::Explicit => "explicit",
            Self::Other(value) => value,
        }
    }
}

/// Invocation policy exposed by the skill.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct SkillInvocationPolicy {
    /// Whether a model may load the skill.
    pub model_invocable: bool,
    /// Whether a human may invoke the skill explicitly.
    pub user_invocable: bool,
}

impl Default for SkillInvocationPolicy {
    fn default() -> Self {
        Self {
            model_invocable: true,
            user_invocable: true,
        }
    }
}

/// Frontmatter fields understood by the skill loader.
///
/// Unknown top-level fields are ignored on purpose so newer skill files stay
/// loadable by older clients.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct SkillFrontmatter {
    /// Kebab-case identifier.
    #[serde(default)]
    pub name: String,
    /// Short routing description shown in the catalog.
    #[serde(default)]
    pub description: String,
    /// Optional free-form version.
    #[serde(default)]
    pub version: Option<String>,
    /// Optional author (a string or an arbitrary mapping).
    #[serde(default, deserialize_with = "deserialize_optional_text")]
    pub author: Option<String>,
    /// Optional license identifier.
    #[serde(default, deserialize_with = "deserialize_optional_text")]
    pub license: Option<String>,
    /// Routing tags.
    #[serde(default, deserialize_with = "deserialize_string_list")]
    pub tags: Vec<String>,
    /// Tools the skill is allowed to use.
    #[serde(
        default,
        alias = "allowed-tools",
        deserialize_with = "deserialize_string_list"
    )]
    pub allowed_tools: Vec<String>,
    /// Arbitrary provider metadata preserved verbatim.
    #[serde(default)]
    pub metadata: BTreeMap<String, Value>,
    /// Optional routing hint kept for parity with the reference harness.
    #[serde(default, alias = "whenToUse")]
    pub when_to_use: Option<String>,
    /// Disables model invocation when true.
    #[serde(default, alias = "disable-model-invocation")]
    pub disable_model_invocation: Option<bool>,
    /// Disables explicit user invocation when false.
    #[serde(default, alias = "user-invocable")]
    pub user_invocable: Option<bool>,
}

/// A parsed skill: frontmatter, Markdown body, and origin.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Skill {
    /// Kebab-case identifier.
    pub name: String,
    /// Short routing description.
    pub description: String,
    /// Optional free-form version.
    pub version: Option<String>,
    /// Optional author.
    pub author: Option<String>,
    /// Optional license identifier.
    pub license: Option<String>,
    /// Routing tags.
    pub tags: Vec<String>,
    /// Tools the skill is allowed to use.
    pub allowed_tools: Vec<String>,
    /// Arbitrary provider metadata.
    pub metadata: BTreeMap<String, Value>,
    /// Optional routing hint.
    pub when_to_use: Option<String>,
    /// Invocation policy derived from frontmatter.
    pub invocation: SkillInvocationPolicy,
    /// Markdown instructions without the frontmatter block.
    pub body: String,
    /// Absolute or caller-supplied path of the source file.
    pub path: PathBuf,
    /// Scope that contributed the skill.
    pub scope: SkillScope,
}

impl Skill {
    /// Returns true when `name` matches the public kebab-case grammar.
    pub fn is_valid_name(name: &str) -> bool {
        !name.is_empty()
            && name.split('-').all(|part| {
                !part.is_empty()
                    && part.chars().all(|character| {
                        character.is_ascii_lowercase() || character.is_ascii_digit()
                    })
            })
    }

    /// Validates the skill's own fields. Cross-file uniqueness is enforced by
    /// the catalog builder.
    pub fn validate(&self) -> std::result::Result<(), String> {
        if !Self::is_valid_name(&self.name) {
            return Err(format!(
                "skill name \"{}\" must be kebab-case (lowercase alphanumeric segments)",
                self.name
            ));
        }
        if self.description.trim().is_empty() {
            return Err(format!("skill \"{}\" requires a description", self.name));
        }
        Ok(())
    }

    /// Invocation policy for this skill.
    pub fn invocation_policy(&self) -> SkillInvocationPolicy {
        self.invocation
    }
}

/// Parses YAML frontmatter into the internal representation.
pub(crate) fn frontmatter_from_yaml(raw: &str) -> std::result::Result<SkillFrontmatter, String> {
    serde_yaml::from_str::<SkillFrontmatter>(raw).map_err(|error| {
        if let Some(location) = error.location() {
            format!(
                "{} (line {}, column {})",
                error,
                location.line(),
                location.column()
            )
        } else {
            error.to_string()
        }
    })
}

fn deserialize_optional_text<'de, D>(
    deserializer: D,
) -> std::result::Result<Option<String>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let value = Value::deserialize(deserializer)?;
    Ok(match value {
        Value::Null => None,
        Value::String(text) => Some(text),
        Value::Bool(flag) => Some(flag.to_string()),
        Value::Number(number) => Some(number.to_string()),
        other => Some(other.to_string()),
    })
}

fn deserialize_string_list<'de, D>(deserializer: D) -> std::result::Result<Vec<String>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let value = Value::deserialize(deserializer)?;
    Ok(match value {
        Value::Null => Vec::new(),
        Value::String(text) => vec![text],
        Value::Array(items) => items
            .into_iter()
            .map(|item| match item {
                Value::String(text) => text,
                other => other.to_string(),
            })
            .collect(),
        other => vec![other.to_string()],
    })
}

/// Builds a skill from parsed frontmatter and a Markdown body.
pub(crate) fn skill_from_parts(
    frontmatter: SkillFrontmatter,
    body: String,
    path: PathBuf,
    scope: SkillScope,
) -> Result<Skill> {
    if frontmatter.name.trim().is_empty() {
        return Err(SkillError::InvalidField {
            path,
            message: "frontmatter requires a non-empty name".to_owned(),
        });
    }
    if frontmatter.description.trim().is_empty() {
        return Err(SkillError::InvalidField {
            path,
            message: "frontmatter requires a non-empty description".to_owned(),
        });
    }
    let invocation = SkillInvocationPolicy {
        model_invocable: !frontmatter.disable_model_invocation.unwrap_or(false),
        user_invocable: frontmatter.user_invocable.unwrap_or(true),
    };
    Ok(Skill {
        name: frontmatter.name,
        description: frontmatter.description,
        version: frontmatter.version,
        author: frontmatter.author,
        license: frontmatter.license,
        tags: frontmatter.tags,
        allowed_tools: frontmatter.allowed_tools,
        metadata: frontmatter.metadata,
        when_to_use: frontmatter.when_to_use,
        invocation,
        body,
        path,
        scope,
    })
}
