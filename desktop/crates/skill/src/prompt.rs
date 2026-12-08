use std::collections::BTreeMap;

use regex::Regex;

use crate::model::Skill;

/// Maximum length of a description rendered in the model-facing catalog.
pub const DEFAULT_CATALOG_DESCRIPTION_MAX_LENGTH: usize = 500;

const AMP: &str = "\u{26}amp;";
const LT: &str = "\u{26}lt;";
const GT: &str = "\u{26}gt;";
const QUOT: &str = "\u{26}quot;";

/// Escapes prose embedded in the model-facing pseudo-XML frames.
pub fn escape_text(value: &str) -> String {
    value.replace('&', AMP).replace('<', LT).replace('>', GT)
}

/// Escapes a value embedded in an XML-like attribute.
pub fn escape_attr(value: &str) -> String {
    value.replace('&', AMP).replace('"', QUOT).replace('<', LT)
}

/// Normalizes a description and truncates it to `max_length` characters.
pub fn catalog_description(value: &str, max_length: usize) -> String {
    let normalized = value.split_whitespace().collect::<Vec<_>>().join(" ");
    if max_length < 4 || normalized.chars().count() <= max_length {
        return normalized;
    }
    let keep = max_length - 3;
    let mut output = normalized.chars().take(keep).collect::<String>();
    output.push_str("...");
    output
}

/// Renders the `<available_skills>` block for the given skills.
pub fn render_catalog_block(skills: &[&Skill]) -> String {
    render_catalog_block_with_limit(skills, DEFAULT_CATALOG_DESCRIPTION_MAX_LENGTH)
}

/// Renders the `<available_skills>` block with an explicit description limit.
pub fn render_catalog_block_with_limit(skills: &[&Skill], max_length: usize) -> String {
    let mut lines = vec!["<available_skills>".to_owned()];
    for skill in skills {
        lines.push(format!(
            "- `{}`: {}",
            skill.name,
            escape_text(&catalog_description(&skill.description, max_length))
        ));
    }
    lines.push("</available_skills>".to_owned());
    lines.join("\n")
}

/// Renders the full model-facing catalog reminder, mirroring the reference
/// harness's `<system-reminder>` shape.
pub fn render_catalog_system_prompt(skills: &[&Skill]) -> String {
    let mut lines = vec![
        "<system-reminder>".to_owned(),
        if skills.is_empty() {
            "No skills could be confirmed in this discovery attempt.".to_owned()
        } else {
            "A skill is a reusable set of task-specific instructions. The following skills are available in this session:".to_owned()
        },
        String::new(),
        render_catalog_block(skills),
        String::new(),
    ];
    if skills.is_empty() {
        lines.push("Wait for an updated catalog before calling the `skill` tool. Do not infer skill instructions from an empty catalog.".to_owned());
    } else {
        lines.push("If the user names a skill, or the task clearly matches a skill's description, call the `skill` tool with the exact skill name before taking task actions. Load all applicable skills, then follow their full instructions. This catalog contains summaries only; do not infer or follow a skill's instructions until it has been loaded.".to_owned());
    }
    lines.push("A user may also invoke a skill directly; its <skill_content> block then appears in this conversation. Follow it, and do not call the `skill` tool again for that skill.".to_owned());
    lines.push("</system-reminder>".to_owned());
    lines.join("\n")
}

/// Extracts the `<available_skills>...</available_skills>` block from a system
/// prompt. Returns `None` when the prompt carries no catalog block.
pub fn extract_catalog_block(system_prompt: &str) -> Option<String> {
    let start = system_prompt.find("<available_skills>")?;
    let rest = &system_prompt[start..];
    let end = rest.find("</available_skills>")? + start + "</available_skills>".len();
    Some(system_prompt[start..end].to_owned())
}

/// One entry parsed out of a rendered catalog block.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CatalogEntry {
    /// Skill name.
    pub name: String,
    /// Catalog description (still escaped).
    pub description: String,
}

/// Parses the entries of a rendered catalog block.
pub fn extract_catalog_entries(block: &str) -> Vec<CatalogEntry> {
    let Some(pattern) = Regex::new(r"(?m)^- `([^`]+)`: (.*)$").ok() else {
        return Vec::new();
    };
    pattern
        .captures_iter(block)
        .filter_map(|capture| {
            let name = capture.get(1)?.as_str().to_owned();
            let description = capture.get(2)?.as_str().to_owned();
            Some(CatalogEntry { name, description })
        })
        .collect()
}

/// Extracts and parses the catalog entries embedded in a system prompt.
pub fn extract_catalog_entries_from_prompt(system_prompt: &str) -> Vec<CatalogEntry> {
    extract_catalog_block(system_prompt)
        .map(|block| extract_catalog_entries(&block))
        .unwrap_or_default()
}

/// Renders the invocation prompt for a skill.
///
/// The prompt carries the name, description, and file path, and asks the model
/// to read the file on demand. This keeps progressive disclosure: only
/// summaries live in the system prompt.
pub fn invocation_prompt(skill: &Skill, arguments: &BTreeMap<String, String>) -> String {
    let mut lines = vec![format!(
        "<skill_invocation name=\"{}\" path=\"{}\">",
        escape_attr(&skill.name),
        escape_attr(&skill.path.to_string_lossy())
    )];
    lines.push(format!("Description: {}", skill.description));
    if !arguments.is_empty() {
        let rendered = arguments
            .iter()
            .map(|(key, value)| format!("{key}={value}"))
            .collect::<Vec<_>>()
            .join(" ");
        lines.push(format!("Arguments: {rendered}"));
    }
    if !skill.tags.is_empty() {
        lines.push(format!("Tags: {}", skill.tags.join(", ")));
    }
    if !skill.allowed_tools.is_empty() {
        lines.push(format!("Allowed tools: {}", skill.allowed_tools.join(", ")));
    }
    lines.push(format!(
        "Read the full skill instructions from `{}` before acting, then follow them.",
        skill.path.display()
    ));
    lines.push("</skill_invocation>".to_owned());
    lines.join("\n")
}

/// Renders the canonical `<skill_content>` block used when a skill body has
/// already been loaded.
pub fn render_skill_content(skill: &Skill) -> String {
    let base = skill
        .path
        .parent()
        .unwrap_or_else(|| std::path::Path::new("."));
    [
        format!("<skill_content name=\"{}\">", escape_attr(&skill.name)),
        "<skill_resources>".to_owned(),
        format!(
            "Base directory for this skill: {}",
            escape_text(&base.to_string_lossy())
        ),
        "Load referenced resources only as needed.".to_owned(),
        "</skill_resources>".to_owned(),
        String::new(),
        "<skill_instructions>".to_owned(),
        skill.body.clone(),
        "</skill_instructions>".to_owned(),
        "</skill_content>".to_owned(),
    ]
    .join("\n")
}

/// Replaces `{{name}}` and `${name}` placeholders with the supplied values.
///
/// The special key `arguments` (or `ARGUMENTS`) receives the values joined by
/// spaces. Unknown placeholders are left untouched.
pub fn interpolate_arguments(content: &str, arguments: &BTreeMap<String, String>) -> String {
    let joined = arguments
        .values()
        .map(String::as_str)
        .collect::<Vec<_>>()
        .join(" ");
    let replacements: BTreeMap<&str, &str> = arguments
        .iter()
        .map(|(key, value)| (key.as_str(), value.as_str()))
        .chain([
            ("arguments", joined.as_str()),
            ("ARGUMENTS", joined.as_str()),
        ])
        .collect();

    let Some(pattern) = Regex::new(r"\{\{\s*([A-Za-z0-9_.-]+)\s*\}\}|\$\{([A-Za-z0-9_.-]+)\}").ok()
    else {
        return content.to_owned();
    };
    pattern
        .replace_all(content, |captures: &regex::Captures<'_>| {
            let key = captures
                .get(1)
                .or_else(|| captures.get(2))
                .map(|value| value.as_str())
                .unwrap_or_default();
            match replacements.get(key) {
                Some(value) => (*value).to_owned(),
                None => captures
                    .get(0)
                    .map_or_else(String::new, |value| value.as_str().to_owned()),
            }
        })
        .into_owned()
}
