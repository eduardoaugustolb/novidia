use std::path::{Path, PathBuf};

use async_trait::async_trait;
use globset::{Glob, GlobMatcher};
use regex::RegexBuilder;
use serde::Deserialize;
use serde_json::{Value, json};
use walkdir::WalkDir;

use crate::context::ToolContext;
use crate::error::{Result, ToolError};
use crate::path::{relative_to_root, resolve_existing};
use crate::tool::{Tool, ToolOutput};

#[derive(Debug, Deserialize)]
struct SearchArgs {
    pattern: String,
    #[serde(default)]
    path: Option<String>,
    #[serde(default)]
    include: Option<String>,
    #[serde(default)]
    max_results: Option<usize>,
    #[serde(default)]
    case_sensitive: Option<bool>,
}

#[derive(Debug, Deserialize)]
struct GlobArgs {
    pattern: String,
    #[serde(default)]
    path: Option<String>,
    #[serde(default)]
    max_results: Option<usize>,
}

pub struct SearchTool;

impl SearchTool {
    pub fn new() -> Self {
        Self
    }
}

impl Default for SearchTool {
    fn default() -> Self {
        Self::new()
    }
}

#[async_trait]
impl Tool for SearchTool {
    fn name(&self) -> &str {
        "search"
    }

    fn description(&self) -> &str {
        "Search file contents with a regular expression. Returns matching lines with line numbers, grouped by file."
    }

    fn input_schema(&self) -> Value {
        json!({
            "type": "object",
            "additionalProperties": false,
            "required": ["pattern"],
            "properties": {
                "pattern": { "type": "string", "minLength": 1, "description": "Regular expression to search for." },
                "path": { "type": "string", "description": "File or directory to search. Defaults to the working root." },
                "include": { "type": "string", "description": "One positive glob filter such as *.rs or *.{ts,tsx}." },
                "max_results": { "type": "integer", "minimum": 1, "description": "Maximum matching lines to return." },
                "case_sensitive": { "type": "boolean", "description": "Whether matching is case-sensitive. Defaults to true." }
            }
        })
    }

    async fn call(&self, args: Value, ctx: &ToolContext) -> Result<ToolOutput> {
        let args: SearchArgs = parse_args(args)?;
        if args.pattern.is_empty() {
            return Err(ToolError::InvalidArguments(
                "pattern must be a non-empty string".into(),
            ));
        }
        let requested = args.path.unwrap_or_else(|| ".".into());
        let root =
            resolve_existing(Path::new(&requested), ctx.root(), ctx.allows_outside_root()).await?;
        let matcher = args
            .include
            .as_deref()
            .map(parse_glob_matcher)
            .transpose()?;
        let expression = RegexBuilder::new(&args.pattern)
            .case_insensitive(!args.case_sensitive.unwrap_or(true))
            .build()
            .map_err(|error| ToolError::InvalidRegex(error.to_string()))?;
        let max_results = args.max_results.unwrap_or(ctx.limits().max_search_results);
        let files = collect_files(&root, matcher.as_ref())?;
        let mut matches = Vec::new();
        let mut seen = 0usize;
        let mut truncated = false;
        for file in files {
            let metadata = tokio::fs::metadata(&file)
                .await
                .map_err(|source| crate::error::io_error(&file, source))?;
            if metadata.len() > ctx.limits().max_read_bytes {
                continue;
            }
            let Ok(content) = tokio::fs::read_to_string(&file).await else {
                continue;
            };
            for (index, line) in content.lines().enumerate() {
                if !expression.is_match(line) {
                    continue;
                }
                seen += 1;
                if matches.len() < max_results {
                    let relative = relative_to_root(&file, ctx.root());
                    matches.push(json!({
                        "path": relative,
                        "lineNumber": index + 1,
                        "line": line,
                    }));
                } else {
                    truncated = true;
                }
            }
        }
        let content = if matches.is_empty() {
            "No matches found".to_owned()
        } else {
            let mut grouped: Vec<(String, Vec<&Value>)> = Vec::new();
            for item in &matches {
                let path = item.get("path").and_then(Value::as_str).unwrap_or_default();
                if let Some((_, group)) = grouped.iter_mut().find(|(name, _)| name == path) {
                    group.push(item);
                } else {
                    grouped.push((path.to_owned(), vec![item]));
                }
            }
            let sections = grouped
                .into_iter()
                .map(|(path, items)| {
                    let rows = items
                        .iter()
                        .map(|item| {
                            format!(
                                "Line {}: {}",
                                item.get("lineNumber")
                                    .and_then(Value::as_u64)
                                    .unwrap_or_default(),
                                item.get("line").and_then(Value::as_str).unwrap_or_default()
                            )
                        })
                        .collect::<Vec<_>>()
                        .join("\n");
                    format!("{path}\n{rows}")
                })
                .collect::<Vec<_>>();
            let header = if truncated {
                format!("Found {} of {seen} matches", matches.len())
            } else if seen == 1 {
                "Found 1 match".to_owned()
            } else {
                format!("Found {seen} matches")
            };
            format!("{header}\n\n{}", sections.join("\n\n"))
        };
        Ok(ToolOutput::new(
            json!({ "matches": matches, "seen": seen, "truncated": truncated }),
            content,
        ))
    }
}

pub struct GlobTool;

impl GlobTool {
    pub fn new() -> Self {
        Self
    }
}

impl Default for GlobTool {
    fn default() -> Self {
        Self::new()
    }
}

#[async_trait]
impl Tool for GlobTool {
    fn name(&self) -> &str {
        "glob"
    }

    fn description(&self) -> &str {
        "Find files whose paths match a glob pattern."
    }

    fn input_schema(&self) -> Value {
        json!({
            "type": "object",
            "additionalProperties": false,
            "required": ["pattern"],
            "properties": {
                "pattern": { "type": "string", "minLength": 1, "description": "Glob pattern such as src/**/*.rs." },
                "path": { "type": "string", "description": "Directory to search. Defaults to the working root." },
                "max_results": { "type": "integer", "minimum": 1, "description": "Maximum paths to return." }
            }
        })
    }

    async fn call(&self, args: Value, ctx: &ToolContext) -> Result<ToolOutput> {
        let args: GlobArgs = parse_args(args)?;
        if args.pattern.trim().is_empty() {
            return Err(ToolError::InvalidArguments(
                "pattern must be a non-empty string".into(),
            ));
        }
        let requested = args.path.unwrap_or_else(|| ".".into());
        let root =
            resolve_existing(Path::new(&requested), ctx.root(), ctx.allows_outside_root()).await?;
        let matcher = parse_glob_matcher(&args.pattern)?;
        let max_results = args.max_results.unwrap_or(ctx.limits().max_search_results);
        let files = collect_files(&root, None)?;
        let mut paths = Vec::new();
        let mut seen = 0usize;
        let mut truncated = false;
        for file in files {
            let relative = file
                .strip_prefix(&root)
                .unwrap_or(&file)
                .to_string_lossy()
                .replace('\\', "/");
            if !matcher.is_match(&relative) {
                continue;
            }
            seen += 1;
            if paths.len() >= max_results {
                truncated = true;
                continue;
            }
            paths.push(json!(relative_to_root(&file, ctx.root())));
        }
        let content = if paths.is_empty() {
            "No files found".to_owned()
        } else {
            let body = paths
                .iter()
                .map(|path| path.as_str().unwrap_or_default())
                .collect::<Vec<_>>()
                .join("\n");
            if truncated {
                format!("{body}\n\n(Showing {} of {seen} paths)", paths.len())
            } else {
                body
            }
        };
        Ok(ToolOutput::new(
            json!({ "paths": paths, "seen": seen, "truncated": truncated }),
            content,
        ))
    }
}

fn parse_args<T: for<'de> Deserialize<'de>>(args: Value) -> Result<T> {
    serde_json::from_value(args).map_err(|error| ToolError::InvalidArguments(error.to_string()))
}

fn parse_glob_matcher(pattern: &str) -> Result<GlobMatcher> {
    if pattern.trim().is_empty() {
        return Err(ToolError::InvalidGlob("pattern must not be empty".into()));
    }
    if pattern.starts_with('!') {
        return Err(ToolError::InvalidGlob(
            "include must be a positive glob; negated patterns are not supported".into(),
        ));
    }
    let glob = Glob::new(pattern).map_err(|error| ToolError::InvalidGlob(error.to_string()))?;
    Ok(glob.compile_matcher())
}

fn collect_files(root: &Path, include: Option<&GlobMatcher>) -> Result<Vec<PathBuf>> {
    let mut files = Vec::new();
    for entry in WalkDir::new(root).follow_links(false) {
        let entry = entry.map_err(|error| {
            let detail = error.to_string();
            ToolError::Io {
                path: root.to_path_buf(),
                source: error
                    .into_io_error()
                    .unwrap_or_else(|| std::io::Error::other(detail)),
            }
        })?;
        if entry.path() == root {
            continue;
        }
        if entry.file_name().to_string_lossy() == ".git" {
            continue;
        }
        if entry.file_type().is_symlink() {
            return Err(ToolError::SymlinkTraversal(entry.path().to_path_buf()));
        }
        if !entry.file_type().is_file() {
            continue;
        }
        if let Some(matcher) = include {
            let relative = entry
                .path()
                .strip_prefix(root)
                .unwrap_or(entry.path())
                .to_string_lossy()
                .replace('\\', "/");
            if !matcher.is_match(&relative) {
                continue;
            }
        }
        files.push(entry.path().to_path_buf());
    }
    files.sort();
    Ok(files)
}
