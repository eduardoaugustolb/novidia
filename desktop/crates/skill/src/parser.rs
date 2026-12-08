use std::path::Path;

use serde_json::{Map, Value};

use crate::error::{Result, SkillError};
use crate::model::{Skill, SkillFrontmatter, SkillScope, frontmatter_from_yaml, skill_from_parts};

/// Frontmatter syntax accepted by the parser.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FrontmatterFormat {
    /// YAML document delimited by `---`.
    Yaml,
    /// Simple TOML document delimited by `---toml` or `+++`.
    Toml,
}

/// Result of splitting a Markdown document into frontmatter and body.
#[derive(Clone, Debug)]
pub struct ParsedDocument {
    /// Parsed frontmatter fields.
    pub frontmatter: SkillFrontmatter,
    /// Markdown body with the frontmatter block removed.
    pub body: String,
    /// Syntax used by the frontmatter block.
    pub format: FrontmatterFormat,
}

/// Parses a skill file from disk.
pub fn parse_skill_file(path: impl AsRef<Path>) -> Result<Skill> {
    let path = path.as_ref();
    let raw = std::fs::read_to_string(path).map_err(|source| SkillError::ReadFailed {
        path: path.to_path_buf(),
        source,
    })?;
    parse_skill_str(
        &raw,
        path,
        SkillScope::Other(path.to_string_lossy().into_owned()),
    )
}

/// Parses a skill document with an explicit origin path and scope.
pub fn parse_skill_str(raw: &str, path: impl AsRef<Path>, scope: SkillScope) -> Result<Skill> {
    let path = path.as_ref().to_path_buf();
    let parsed = parse_document(raw, &path)?;
    skill_from_parts(parsed.frontmatter, parsed.body, path, scope)
}

/// Splits and parses the frontmatter of a Markdown document.
pub fn parse_document(raw: &str, path: impl AsRef<Path>) -> Result<ParsedDocument> {
    let path = path.as_ref().to_path_buf();
    let (format, yaml, body) = split_frontmatter(raw, &path)?;
    let frontmatter = match format {
        FrontmatterFormat::Yaml => match frontmatter_from_yaml(&yaml) {
            Ok(frontmatter) => frontmatter,
            Err(yaml_error) => match parse_simple_toml(&yaml) {
                Ok(frontmatter) => frontmatter,
                Err((line, column, toml_error)) => {
                    return Err(SkillError::InvalidFrontmatter {
                        path,
                        line,
                        column,
                        message: format!("YAML: {yaml_error}; TOML: {toml_error}"),
                    });
                }
            },
        },
        FrontmatterFormat::Toml => match parse_simple_toml(&yaml) {
            Ok(frontmatter) => frontmatter,
            Err((line, column, message)) => {
                return Err(SkillError::InvalidFrontmatter {
                    path,
                    line,
                    column,
                    message,
                });
            }
        },
    };
    Ok(ParsedDocument {
        frontmatter,
        body: body.trim().to_owned(),
        format,
    })
}

/// Splits a document into its frontmatter block and Markdown body.
fn split_frontmatter(raw: &str, path: &Path) -> Result<(FrontmatterFormat, String, String)> {
    let mut lines = raw.lines();
    let first = lines.next().ok_or_else(|| SkillError::MissingFrontmatter {
        path: path.to_path_buf(),
    })?;
    let (format, closing) = match first.trim_end_matches('\r') {
        "---" => (FrontmatterFormat::Yaml, "---"),
        "---toml" => (FrontmatterFormat::Toml, "---"),
        "+++toml" | "+++" => (FrontmatterFormat::Toml, "+++"),
        _ => {
            return Err(SkillError::MissingFrontmatter {
                path: path.to_path_buf(),
            });
        }
    };

    let mut frontmatter_lines: Vec<&str> = Vec::new();
    let mut body_lines: Vec<&str> = Vec::new();
    let mut in_frontmatter = true;
    for line in lines {
        if in_frontmatter && line.trim_end_matches('\r') == closing {
            in_frontmatter = false;
            continue;
        }
        if in_frontmatter {
            frontmatter_lines.push(line);
        } else {
            body_lines.push(line);
        }
    }
    if in_frontmatter {
        return Err(SkillError::UnterminatedFrontmatter {
            path: path.to_path_buf(),
        });
    }
    Ok((format, frontmatter_lines.join("\n"), body_lines.join("\n")))
}

/// Parses a small TOML subset: `key = value` assignments, `[section]` tables,
/// strings, booleans, numbers, and arrays of scalars.
fn parse_simple_toml(raw: &str) -> std::result::Result<SkillFrontmatter, (usize, usize, String)> {
    let mut values = Map::<String, Value>::new();
    let mut section = String::new();
    for (index, line) in raw.lines().enumerate() {
        let line_number = index + 1;
        let trimmed = strip_comment(line).trim();
        if trimmed.is_empty() {
            continue;
        }
        if let Some(name) = trimmed
            .strip_prefix('[')
            .and_then(|rest| rest.strip_suffix(']'))
        {
            section = name.trim().trim_matches('"').to_owned();
            if section.is_empty() {
                return Err((line_number, 1, "empty TOML table name".to_owned()));
            }
            continue;
        }
        let Some((key, value)) = trimmed.split_once('=') else {
            return Err((
                line_number,
                1,
                format!("expected `key = value`, found `{trimmed}`"),
            ));
        };
        let key = key.trim().trim_matches('"').trim_matches('\'');
        if key.is_empty() {
            return Err((line_number, 1, "empty TOML key".to_owned()));
        }
        let (value, consumed) = parse_toml_value(value.trim(), line_number)?;
        let _ = consumed;
        let full_key = if section.is_empty() {
            key.to_owned()
        } else {
            format!("{section}.{key}")
        };
        values.insert(full_key, value);
    }

    let mut frontmatter = SkillFrontmatter::default();
    let mut metadata = Map::<String, Value>::new();
    for (key, value) in values {
        match key.as_str() {
            "name" => frontmatter.name = value_as_string(&value),
            "description" => frontmatter.description = value_as_string(&value),
            "version" => frontmatter.version = Some(value_as_string(&value)),
            "author" => frontmatter.author = Some(value_as_string(&value)),
            "license" => frontmatter.license = Some(value_as_string(&value)),
            "tags" => frontmatter.tags = value_as_string_list(&value),
            "allowed-tools" | "allowed_tools" => {
                frontmatter.allowed_tools = value_as_string_list(&value)
            }
            "metadata" => {
                if let Value::Object(map) = value {
                    metadata = map;
                }
            }
            key if key.starts_with("metadata.") => {
                let name = key.trim_start_matches("metadata.").to_owned();
                metadata.insert(name, value);
            }
            _ => {}
        }
    }
    frontmatter.metadata = metadata.into_iter().collect();
    Ok(frontmatter)
}

fn strip_comment(line: &str) -> &str {
    let bytes = line.as_bytes();
    let mut in_string = false;
    let mut quote = b'"';
    for (index, byte) in bytes.iter().enumerate() {
        if *byte == b'\\' && in_string {
            continue;
        }
        if in_string && *byte == quote {
            in_string = false;
            continue;
        }
        if !in_string && (*byte == b'"' || *byte == b'\'') {
            in_string = true;
            quote = *byte;
            continue;
        }
        if !in_string && *byte == b'#' {
            return &line[..index];
        }
    }
    line
}

fn parse_toml_value(
    raw: &str,
    line: usize,
) -> std::result::Result<(Value, usize), (usize, usize, String)> {
    if raw.is_empty() {
        return Err((line, 1, "missing TOML value".to_owned()));
    }
    if raw.starts_with('"') || raw.starts_with('\'') {
        let quote = raw.as_bytes()[0];
        let mut escaped = false;
        for (index, byte) in raw.bytes().enumerate().skip(1) {
            if escaped {
                escaped = false;
                continue;
            }
            if quote == b'"' && byte == b'\\' {
                escaped = true;
                continue;
            }
            if byte == quote {
                let literal = &raw[..=index];
                let value = if quote == b'"' {
                    serde_json::from_str::<String>(literal).map_err(|error| {
                        (line, index + 1, format!("invalid TOML string: {error}"))
                    })?
                } else {
                    literal[1..literal.len() - 1].to_owned()
                };
                return Ok((Value::String(value), index + 1));
            }
        }
        return Err((line, 1, "unterminated TOML string".to_owned()));
    }
    if raw.starts_with('[') {
        let end = raw
            .find(']')
            .ok_or((line, 1, "unterminated TOML array".to_owned()))?;
        let inner = &raw[1..end];
        let mut items = Vec::new();
        for part in split_array_items(inner) {
            let part = part.trim();
            if part.is_empty() {
                continue;
            }
            let (value, _) = parse_toml_value(part, line)?;
            items.push(value);
        }
        return Ok((Value::Array(items), end + 1));
    }
    match raw {
        "true" => return Ok((Value::Bool(true), raw.len())),
        "false" => return Ok((Value::Bool(false), raw.len())),
        _ => {}
    }
    if let Ok(number) = raw.parse::<i64>() {
        return Ok((Value::from(number), raw.len()));
    }
    if let Ok(number) = raw.parse::<f64>() {
        if let Some(value) = serde_json::Number::from_f64(number) {
            return Ok((Value::Number(value), raw.len()));
        }
    }
    Err((line, 1, format!("unsupported TOML value `{raw}`")))
}

fn split_array_items(raw: &str) -> Vec<&str> {
    let mut items = Vec::new();
    let mut start = 0;
    let mut in_string = false;
    let mut quote = b'"';
    for (index, byte) in raw.bytes().enumerate() {
        if in_string {
            if byte == quote {
                in_string = false;
            }
            continue;
        }
        match byte {
            b'"' | b'\'' => {
                in_string = true;
                quote = byte;
            }
            b',' => {
                items.push(&raw[start..index]);
                start = index + 1;
            }
            _ => {}
        }
    }
    items.push(&raw[start..]);
    items
}

fn value_as_string(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        Value::Null => String::new(),
        other => other.to_string(),
    }
}

fn value_as_string_list(value: &Value) -> Vec<String> {
    match value {
        Value::Array(items) => items.iter().map(value_as_string).collect(),
        Value::Null => Vec::new(),
        other => vec![value_as_string(other)],
    }
}

/// Convenience alias used by tests and callers that already own a path.
pub fn parse_skill_at(path: impl AsRef<Path>) -> Result<Skill> {
    parse_skill_file(path)
}

/// Returns the canonical origin path of a parsed file.
pub fn origin_path(skill: &Skill) -> &Path {
    skill.path.as_path()
}
