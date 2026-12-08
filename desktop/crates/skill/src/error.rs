use std::path::PathBuf;

use thiserror::Error;

/// Errors produced while parsing, validating, or loading skills.
#[derive(Debug, Error)]
pub enum SkillError {
    /// The file does not start with a supported frontmatter delimiter.
    #[error("missing frontmatter in skill file {path}")]
    MissingFrontmatter { path: PathBuf },

    /// The frontmatter block was opened but never closed.
    #[error("unterminated frontmatter in skill file {path}")]
    UnterminatedFrontmatter { path: PathBuf },

    /// The frontmatter could not be parsed as YAML or simple TOML.
    #[error("invalid frontmatter in {path} at line {line}, column {column}: {message}")]
    InvalidFrontmatter {
        path: PathBuf,
        line: usize,
        column: usize,
        message: String,
    },

    /// A required frontmatter field is missing or has the wrong type.
    #[error("invalid skill file {path}: {message}")]
    InvalidField { path: PathBuf, message: String },

    /// The requested skill is not present in the catalog.
    #[error("skill \"{0}\" was not found")]
    NotFound(String),

    /// The requested skill name does not use the public kebab-case grammar.
    #[error("invalid skill name \"{0}\"")]
    InvalidName(String),

    /// The skill file could not be read.
    #[error("failed to read skill file {path}: {source}")]
    ReadFailed {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
}

/// A validation or discovery problem attached to one skill file.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SkillErrorReport {
    /// Skill name, when the frontmatter provided a usable one.
    pub name: Option<String>,
    /// File that produced the report.
    pub path: PathBuf,
    /// Stable machine-readable category.
    pub kind: SkillErrorKind,
    /// Human-readable explanation.
    pub message: String,
}

/// Categories reported for an individual skill.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SkillErrorKind {
    /// The file could not be parsed.
    Parse,
    /// The skill name or another field violates the schema.
    Validation,
    /// Another skill with the same name won precedence.
    Duplicate,
    /// The root directory could not be scanned.
    Discovery,
}

impl SkillErrorReport {
    /// Builds a report for `path`.
    pub fn new(
        name: Option<String>,
        path: PathBuf,
        kind: SkillErrorKind,
        message: impl Into<String>,
    ) -> Self {
        Self {
            name,
            path,
            kind,
            message: message.into(),
        }
    }
}

/// Convenience result alias for this crate.
pub type Result<T> = std::result::Result<T, SkillError>;
