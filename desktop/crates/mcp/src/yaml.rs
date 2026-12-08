//! A small YAML reader for MCP configuration files.
//!
//! The crate deliberately has no YAML dependency, so this module implements
//! the subset that MCP server lists need: nested mappings, sequences, plain
//! and quoted scalars, inline flow collections and comments. Anything the
//! reader does not understand is reported as a configuration error instead of
//! being silently ignored.

use serde_json::{Map, Value};

use crate::error::{McpError, McpResult};

#[derive(Debug, Clone)]
struct Line {
    indent: usize,
    content: String,
}

#[derive(Debug)]
struct Parser {
    lines: Vec<Line>,
    position: usize,
}

/// Parse a YAML document into a JSON value.
pub fn parse_yaml(text: &str) -> McpResult<Value> {
    let lines = tokenize(text);
    let mut parser = Parser { lines, position: 0 };
    if parser.lines.is_empty() {
        return Ok(Value::Null);
    }
    let base_indent = parser.lines[0].indent;
    let (value, _) = parser.parse_block(base_indent)?;
    if parser.position < parser.lines.len() {
        return Err(McpError::Config(format!(
            "unexpected content at line {}: {:?}",
            parser.position + 1,
            parser.lines[parser.position].content
        )));
    }
    Ok(value)
}

fn tokenize(text: &str) -> Vec<Line> {
    let mut lines = Vec::new();
    for raw in text.lines() {
        let without_trailing = raw.trim_end();
        let trimmed = without_trailing.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        if trimmed == "---" || trimmed == "..." {
            continue;
        }
        let indent = without_trailing.len() - without_trailing.trim_start().len();
        let content = strip_comment(without_trailing.trim_start());
        if content.trim().is_empty() {
            continue;
        }
        lines.push(Line {
            indent,
            content: content.trim_end().to_string(),
        });
    }
    lines
}

fn strip_comment(content: &str) -> String {
    let mut result = String::new();
    let mut quote: Option<char> = None;
    let mut previous = ' ';
    for character in content.chars() {
        match quote {
            Some(active) => {
                result.push(character);
                if character == active && previous != '\\' {
                    quote = None;
                }
            }
            None => {
                if character == '"' || character == '\'' {
                    quote = Some(character);
                    result.push(character);
                } else if character == '#' && (previous == ' ' || previous == '\t') {
                    break;
                } else {
                    result.push(character);
                }
            }
        }
        previous = character;
    }
    result.trim_end().to_string()
}

impl Parser {
    fn current(&self) -> Option<&Line> {
        self.lines.get(self.position)
    }

    fn parse_block(&mut self, indent: usize) -> McpResult<(Value, usize)> {
        let Some(line) = self.current() else {
            return Ok((Value::Null, self.position));
        };
        if line.indent < indent {
            return Ok((Value::Null, self.position));
        }
        if is_sequence_entry(&line.content) {
            self.parse_sequence(line.indent)
        } else {
            self.parse_mapping(line.indent)
        }
    }

    fn parse_mapping(&mut self, indent: usize) -> McpResult<(Value, usize)> {
        let mut map = Map::new();
        while let Some(line) = self.current() {
            if line.indent < indent {
                break;
            }
            if line.indent > indent {
                return Err(McpError::Config(format!(
                    "unexpected indentation in YAML at `{}`",
                    line.content
                )));
            }
            if is_sequence_entry(&line.content) {
                break;
            }
            let content = line.content.clone();
            let (key, rest) = split_key(&content)?;
            self.position += 1;
            let value = if rest.trim().is_empty() {
                self.parse_nested(indent)?
            } else {
                parse_scalar(rest.trim())?
            };
            map.insert(key, value);
        }
        Ok((Value::Object(map), self.position))
    }

    fn parse_nested(&mut self, indent: usize) -> McpResult<Value> {
        let Some(next) = self.current() else {
            return Ok(Value::Null);
        };
        if next.indent > indent {
            let (value, _) = self.parse_block(next.indent)?;
            return Ok(value);
        }
        if next.indent == indent && is_sequence_entry(&next.content) {
            let (value, _) = self.parse_sequence(indent)?;
            return Ok(value);
        }
        Ok(Value::Null)
    }

    fn parse_sequence(&mut self, indent: usize) -> McpResult<(Value, usize)> {
        let mut items = Vec::new();
        while let Some(line) = self.current() {
            if line.indent != indent || !is_sequence_entry(&line.content) {
                break;
            }
            let content = line.content.clone();
            let rest = content[1..].trim_start().to_string();
            let rest_indent = indent + (content.len() - content[1..].trim_start().len());
            if rest.is_empty() {
                self.position += 1;
                let value = self.parse_nested(indent)?;
                items.push(value);
                continue;
            }
            if looks_like_mapping(&rest) {
                self.lines[self.position] = Line {
                    indent: rest_indent,
                    content: rest,
                };
                let (value, _) = self.parse_mapping(rest_indent)?;
                items.push(value);
                continue;
            }
            self.position += 1;
            items.push(parse_scalar(&rest)?);
        }
        Ok((Value::Array(items), self.position))
    }
}

fn is_sequence_entry(content: &str) -> bool {
    content == "-" || content.starts_with("- ")
}

fn looks_like_mapping(content: &str) -> bool {
    split_key(content).is_ok()
}

fn split_key(content: &str) -> McpResult<(String, String)> {
    let mut quote: Option<char> = None;
    let bytes: Vec<char> = content.chars().collect();
    for (index, character) in bytes.iter().enumerate() {
        match quote {
            Some(active) => {
                if *character == active {
                    quote = None;
                }
            }
            None => {
                if *character == '"' || *character == '\'' {
                    quote = Some(*character);
                } else if *character == ':' {
                    let next = bytes.get(index + 1);
                    if next.is_none() || next == Some(&' ') {
                        let key: String = bytes[..index].iter().collect();
                        let value: String = bytes[index + 1..].iter().collect();
                        let key = unquote(key.trim())?;
                        return Ok((key, value));
                    }
                }
            }
        }
    }
    Err(McpError::Config(format!(
        "the YAML line `{content}` is not a `key: value` pair"
    )))
}

fn unquote(text: &str) -> McpResult<String> {
    if text.len() >= 2 && text.starts_with('"') && text.ends_with('"') {
        return Ok(text[1..text.len() - 1]
            .replace("\\n", "\n")
            .replace("\\t", "\t")
            .replace("\\\"", "\"")
            .replace("\\\\", "\\"));
    }
    if text.len() >= 2 && text.starts_with('\'') && text.ends_with('\'') {
        return Ok(text[1..text.len() - 1].replace("''", "'"));
    }
    Ok(text.to_string())
}

fn parse_scalar(text: &str) -> McpResult<Value> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return Ok(Value::Null);
    }
    if trimmed.starts_with('[') {
        return parse_flow_sequence(trimmed);
    }
    if trimmed.starts_with('{') {
        return parse_flow_mapping(trimmed);
    }
    if trimmed.starts_with('"') || trimmed.starts_with('\'') {
        return Ok(Value::String(unquote(trimmed)?));
    }
    match trimmed {
        "null" | "Null" | "NULL" | "~" => return Ok(Value::Null),
        "true" | "True" | "TRUE" | "yes" | "Yes" | "on" => return Ok(Value::Bool(true)),
        "false" | "False" | "FALSE" | "no" | "No" | "off" => return Ok(Value::Bool(false)),
        _ => {}
    }
    if let Ok(number) = trimmed.parse::<i64>() {
        return Ok(Value::Number(number.into()));
    }
    if let Ok(number) = trimmed.parse::<f64>()
        && let Some(number) = serde_json::Number::from_f64(number)
    {
        return Ok(Value::Number(number));
    }
    Ok(Value::String(trimmed.to_string()))
}

fn parse_flow_sequence(text: &str) -> McpResult<Value> {
    let inner = text
        .strip_prefix('[')
        .and_then(|value| value.strip_suffix(']'))
        .ok_or_else(|| McpError::Config(format!("invalid YAML flow sequence: {text}")))?;
    let mut items = Vec::new();
    for part in split_flow(inner) {
        let part = part.trim();
        if part.is_empty() {
            continue;
        }
        items.push(parse_scalar(part)?);
    }
    Ok(Value::Array(items))
}

fn parse_flow_mapping(text: &str) -> McpResult<Value> {
    let inner = text
        .strip_prefix('{')
        .and_then(|value| value.strip_suffix('}'))
        .ok_or_else(|| McpError::Config(format!("invalid YAML flow mapping: {text}")))?;
    let mut map = Map::new();
    for part in split_flow(inner) {
        let part = part.trim();
        if part.is_empty() {
            continue;
        }
        let (key, value) = split_key(part)?;
        map.insert(key, parse_scalar(value.trim())?);
    }
    Ok(Value::Object(map))
}

fn split_flow(text: &str) -> Vec<String> {
    let mut parts = Vec::new();
    let mut current = String::new();
    let mut depth = 0_usize;
    let mut quote: Option<char> = None;
    for character in text.chars() {
        match quote {
            Some(active) => {
                current.push(character);
                if character == active {
                    quote = None;
                }
            }
            None => match character {
                '"' | '\'' => {
                    quote = Some(character);
                    current.push(character);
                }
                '[' | '{' => {
                    depth += 1;
                    current.push(character);
                }
                ']' | '}' => {
                    depth = depth.saturating_sub(1);
                    current.push(character);
                }
                ',' if depth == 0 => {
                    parts.push(current.clone());
                    current.clear();
                }
                _ => current.push(character),
            },
        }
    }
    if !current.trim().is_empty() {
        parts.push(current);
    }
    parts
}

#[cfg(test)]
mod tests {
    use super::parse_yaml;
    use serde_json::json;

    #[test]
    fn a_nested_mapping_is_read() {
        let value = parse_yaml(
            "mcpServers:\n  docs:\n    type: stdio\n    command: docs-server\n    args:\n      - --port\n      - '0'\n",
        )
        .expect("the document is valid");
        assert_eq!(
            value,
            json!({
                "mcpServers": {
                    "docs": {
                        "type": "stdio",
                        "command": "docs-server",
                        "args": ["--port", "0"]
                    }
                }
            })
        );
    }

    #[test]
    fn comments_and_quotes_are_handled() {
        let value = parse_yaml(
            "# a comment\nname: \"quoted: value\" # trailing comment\ncount: 3\nflag: true\nempty:\n",
        )
        .expect("the document is valid");
        assert_eq!(value["name"], json!("quoted: value"));
        assert_eq!(value["count"], json!(3));
        assert_eq!(value["flag"], json!(true));
        assert_eq!(value["empty"], json!(null));
    }

    #[test]
    fn flow_collections_are_read() {
        let value =
            parse_yaml("args: [\"a\", b]\nenv: {A: 1, B: two}\n").expect("the document is valid");
        assert_eq!(value["args"], json!(["a", "b"]));
        assert_eq!(value["env"], json!({ "A": 1, "B": "two" }));
    }

    #[test]
    fn a_list_of_mappings_is_read() {
        let value = parse_yaml(
            "servers:\n  - name: first\n    url: https://example.com\n  - name: second\n    url: https://other.example.com\n",
        )
        .expect("the document is valid");
        assert_eq!(value["servers"][0]["name"], json!("first"));
        assert_eq!(
            value["servers"][1]["url"],
            json!("https://other.example.com")
        );
    }
}
