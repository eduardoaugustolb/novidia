//! Skill discovery, parsing, cataloging, and model-facing prompts.
//!
//! The crate mirrors the skill capability of the DeepSeek Harness: Markdown
//! files carry YAML (or simple TOML) frontmatter, directories contribute
//! skills to a catalog with deterministic precedence, and the agent only sees
//! summaries until a skill body is loaded on demand.

mod catalog;
mod error;
mod manager;
mod model;
mod parser;
mod prompt;

pub use catalog::{SkillCatalog, SkillSummary};
pub use error::{Result, SkillError, SkillErrorKind, SkillErrorReport};
pub use manager::{SkillLoadHook, SkillManager, SkillManagerConfig, SkillRoot};
pub use model::{Skill, SkillFrontmatter, SkillInvocationPolicy, SkillScope};
pub use parser::{
    FrontmatterFormat, ParsedDocument, origin_path, parse_document, parse_skill_at,
    parse_skill_file, parse_skill_str,
};
pub use prompt::{
    CatalogEntry, DEFAULT_CATALOG_DESCRIPTION_MAX_LENGTH, catalog_description, escape_attr,
    escape_text, extract_catalog_block, extract_catalog_entries,
    extract_catalog_entries_from_prompt, interpolate_arguments, invocation_prompt,
    render_catalog_block, render_catalog_block_with_limit, render_catalog_system_prompt,
    render_skill_content,
};
