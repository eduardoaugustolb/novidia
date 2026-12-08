use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use async_trait::async_trait;
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::io::AsyncWriteExt;

use crate::context::ToolContext;
use crate::error::{Result, ToolError};
use crate::path::{relative_to_root, resolve_existing, resolve_for_write};
use crate::tool::{Tool, ToolOutput};

const DEFAULT_READ_LIMIT: usize = 2000;
const MAX_READ_LINE_LENGTH: usize = 2000;

#[derive(Debug, Deserialize)]
struct ReadArgs {
    #[serde(default)]
    file_path: Option<String>,
    #[serde(default)]
    path: Option<String>,
    #[serde(default)]
    offset: Option<usize>,
    #[serde(default)]
    limit: Option<usize>,
    #[serde(default)]
    encoding: Option<String>,
}

#[derive(Debug, Deserialize)]
struct WriteArgs {
    file_path: String,
    content: String,
}

#[derive(Debug, Deserialize)]
struct EditArgs {
    file_path: String,
    old_string: String,
    new_string: String,
    #[serde(default)]
    replace_all: bool,
}

#[derive(Debug, Deserialize)]
struct ListArgs {
    #[serde(default)]
    path: Option<String>,
    #[serde(default)]
    recursive: bool,
    #[serde(default)]
    max_results: Option<usize>,
}

#[derive(Debug, Deserialize)]
struct CreateDirectoryArgs {
    path: String,
    #[serde(default = "default_true")]
    recursive: bool,
}

#[derive(Debug, Deserialize)]
struct MoveArgs {
    source: String,
    destination: String,
}

#[derive(Debug, Deserialize)]
struct DeleteArgs {
    path: String,
}

pub struct ReadFileTool;

impl ReadFileTool {
    pub fn new() -> Self {
        Self
    }
}

impl Default for ReadFileTool {
    fn default() -> Self {
        Self::new()
    }
}

#[async_trait]
impl Tool for ReadFileTool {
    fn name(&self) -> &str {
        "read_file"
    }

    fn description(&self) -> &str {
        "Read a text file and return a bounded, line-numbered window."
    }

    fn input_schema(&self) -> Value {
        json!({
            "type": "object",
            "additionalProperties": false,
            "required": ["file_path"],
            "properties": {
                "file_path": { "type": "string", "description": "Path to read, relative to the working root or absolute inside it." },
                "offset": { "type": "integer", "minimum": 1, "description": "1-based first line to return. Defaults to 1." },
                "limit": { "type": "integer", "minimum": 1, "description": "Maximum number of lines to return. Defaults to 2000." },
                "encoding": { "type": "string", "enum": ["utf-8", "utf-16le", "latin1"], "description": "Text encoding. Defaults to utf-8." }
            }
        })
    }

    async fn call(&self, args: Value, ctx: &ToolContext) -> Result<ToolOutput> {
        let args: ReadArgs = parse_args(args)?;
        let requested = args.file_path.or(args.path).ok_or_else(|| {
            ToolError::InvalidArguments("file_path must be a non-empty string".into())
        })?;
        if requested.trim().is_empty() {
            return Err(ToolError::InvalidArguments(
                "file_path must be a non-empty string".into(),
            ));
        }
        let offset = args.offset.unwrap_or(1);
        let limit = args.limit.unwrap_or(DEFAULT_READ_LIMIT);
        if offset == 0 {
            return Err(ToolError::InvalidArguments(
                "offset must be a positive integer".into(),
            ));
        }
        if limit == 0 {
            return Err(ToolError::InvalidArguments(
                "limit must be a positive integer".into(),
            ));
        }
        let path =
            resolve_existing(Path::new(&requested), ctx.root(), ctx.allows_outside_root()).await?;
        let metadata = tokio::fs::metadata(&path)
            .await
            .map_err(|source| crate::error::io_error(&path, source))?;
        if !metadata.is_file() {
            return Err(ToolError::InvalidArguments(format!(
                "not a regular file: {}",
                path.display()
            )));
        }
        if metadata.len() > ctx.limits().max_read_bytes {
            return Err(ToolError::TooLarge {
                path,
                size: metadata.len(),
                limit: ctx.limits().max_read_bytes,
            });
        }
        let bytes = tokio::fs::read(&path)
            .await
            .map_err(|source| crate::error::io_error(&path, source))?;
        if bytes.len() as u64 > ctx.limits().max_read_bytes {
            return Err(ToolError::TooLarge {
                path,
                size: bytes.len() as u64,
                limit: ctx.limits().max_read_bytes,
            });
        }
        let encoding = args.encoding.as_deref().unwrap_or("utf-8");
        let text = decode_bytes(&bytes, encoding)?;
        let total_lines = text.lines().count();
        if offset > total_lines && !(total_lines == 0 && offset == 1) {
            return Err(ToolError::NotFound(path));
        }
        let mut output_bytes = 0usize;
        let mut truncated_by_bytes = false;
        let mut lines = Vec::new();
        for (index, line) in text.lines().enumerate() {
            let number = index + 1;
            if number < offset || lines.len() >= limit {
                continue;
            }
            let truncated_line = if line.chars().count() > MAX_READ_LINE_LENGTH {
                let prefix: String = line.chars().take(MAX_READ_LINE_LENGTH).collect();
                format!("{prefix}... (line truncated to {MAX_READ_LINE_LENGTH} chars)")
            } else {
                line.to_owned()
            };
            let line_bytes = truncated_line.len() + usize::from(!lines.is_empty());
            if output_bytes + line_bytes > ctx.limits().max_output_bytes {
                truncated_by_bytes = true;
                break;
            }
            output_bytes += line_bytes;
            lines.push(json!({ "number": number, "text": truncated_line }));
        }
        let display_path = relative_to_root(&path, ctx.root());
        let end_line = lines
            .last()
            .and_then(|line| line.get("number"))
            .and_then(Value::as_u64)
            .unwrap_or_else(|| offset.saturating_sub(1) as u64);
        let footer = if truncated_by_bytes {
            format!(
                "(Output capped. Showing lines {offset}-{end_line}. Use offset={} to continue.)",
                end_line + 1
            )
        } else if end_line < total_lines as u64 {
            format!(
                "(Showing lines {offset}-{end_line} of {total_lines}. Use offset={} to continue.)",
                end_line + 1
            )
        } else {
            format!("(End of file - total {total_lines} lines)")
        };
        let body = if lines.is_empty() {
            footer
        } else {
            let numbered = lines
                .iter()
                .map(|line| {
                    format!(
                        "{}: {}",
                        line.get("number")
                            .and_then(Value::as_u64)
                            .unwrap_or_default(),
                        line.get("text").and_then(Value::as_str).unwrap_or_default()
                    )
                })
                .collect::<Vec<_>>()
                .join("\n");
            format!("{numbered}\n\n{footer}")
        };
        let content = format!(
            "<path>{display_path}</path>\n<type>file</type>\n<content>\n{body}\n</content>"
        );
        Ok(ToolOutput::new(
            json!({
                "path": display_path,
                "offset": offset,
                "lines": lines,
                "totalLines": total_lines,
                "truncatedByBytes": truncated_by_bytes,
                "encoding": encoding,
            }),
            content,
        ))
    }
}

pub struct WriteFileTool;

impl WriteFileTool {
    pub fn new() -> Self {
        Self
    }
}

impl Default for WriteFileTool {
    fn default() -> Self {
        Self::new()
    }
}

#[async_trait]
impl Tool for WriteFileTool {
    fn name(&self) -> &str {
        "write_file"
    }

    fn description(&self) -> &str {
        "Create or fully replace a text file."
    }

    fn input_schema(&self) -> Value {
        json!({
            "type": "object",
            "additionalProperties": false,
            "required": ["file_path", "content"],
            "properties": {
                "file_path": { "type": "string", "description": "Path to write, relative to the working root or absolute inside it." },
                "content": { "type": "string", "description": "Complete UTF-8 text content to write." }
            }
        })
    }

    async fn call(&self, args: Value, ctx: &ToolContext) -> Result<ToolOutput> {
        let args: WriteArgs = parse_args(args)?;
        if args.file_path.trim().is_empty() {
            return Err(ToolError::InvalidArguments(
                "file_path must be a non-empty string".into(),
            ));
        }
        if args.content.len() as u64 > ctx.limits().max_write_bytes {
            return Err(ToolError::TooLarge {
                path: PathBuf::from(&args.file_path),
                size: args.content.len() as u64,
                limit: ctx.limits().max_write_bytes,
            });
        }
        let path = resolve_for_write(
            Path::new(&args.file_path),
            ctx.root(),
            ctx.allows_outside_root(),
        )
        .await?;
        let existed = tokio::fs::symlink_metadata(&path).await.is_ok();
        ctx.approve_with_args(
            self.name(),
            "write",
            Some(&path),
            &format!("Write {} bytes to {}", args.content.len(), path.display()),
            true,
            Some(json!({
                "file_path": relative_to_root(&path, ctx.root()),
                "content": args.content,
            })),
        )
        .await?;
        atomic_write(&path, args.content.as_bytes()).await?;
        let display_path = relative_to_root(&path, ctx.root());
        let operation = if existed { "update" } else { "create" };
        let content = format!(
            "<path>{display_path}</path>\n<type>file</type>\n<content>\n{} file\n</content>",
            if existed { "Updated" } else { "Created" }
        );
        Ok(ToolOutput::new(
            json!({ "path": display_path, "operation": operation, "bytes": args.content.len() }),
            content,
        ))
    }
}

pub struct EditFileTool;

impl EditFileTool {
    pub fn new() -> Self {
        Self
    }
}

impl Default for EditFileTool {
    fn default() -> Self {
        Self::new()
    }
}

#[async_trait]
impl Tool for EditFileTool {
    fn name(&self) -> &str {
        "edit_file"
    }

    fn description(&self) -> &str {
        "Edit an existing text file by replacing literal text. The match must be unique unless replace_all is true."
    }

    fn input_schema(&self) -> Value {
        json!({
            "type": "object",
            "additionalProperties": false,
            "required": ["file_path", "old_string", "new_string"],
            "properties": {
                "file_path": { "type": "string", "description": "Path to edit." },
                "old_string": { "type": "string", "minLength": 1, "description": "Literal text to replace." },
                "new_string": { "type": "string", "description": "Literal replacement text; an empty string deletes the match." },
                "replace_all": { "type": "boolean", "description": "Replace every occurrence. Defaults to false; otherwise old_string must occur exactly once." }
            }
        })
    }

    async fn call(&self, args: Value, ctx: &ToolContext) -> Result<ToolOutput> {
        let args: EditArgs = parse_args(args)?;
        if args.file_path.trim().is_empty() {
            return Err(ToolError::InvalidArguments(
                "file_path must be a non-empty string".into(),
            ));
        }
        if args.old_string.is_empty() {
            return Err(ToolError::InvalidArguments(
                "old_string must be a non-empty string".into(),
            ));
        }
        if args.old_string == args.new_string {
            return Err(ToolError::InvalidArguments(
                "old_string and new_string must differ".into(),
            ));
        }
        let path = resolve_existing(
            Path::new(&args.file_path),
            ctx.root(),
            ctx.allows_outside_root(),
        )
        .await?;
        let metadata = tokio::fs::metadata(&path)
            .await
            .map_err(|source| crate::error::io_error(&path, source))?;
        if metadata.len() > ctx.limits().max_read_bytes {
            return Err(ToolError::TooLarge {
                path,
                size: metadata.len(),
                limit: ctx.limits().max_read_bytes,
            });
        }
        let before = tokio::fs::read_to_string(&path)
            .await
            .map_err(|source| crate::error::io_error(&path, source))?;
        let matches = before.matches(&args.old_string).count();
        if matches == 0 {
            let hint = find_closest_line_hint(&before, &args.old_string)
                .map(|line| format!(" Possible match near line {line} (check indentation/whitespace)."))
                .unwrap_or_default();
            return Err(ToolError::InvalidArguments(format!(
                "old_string was not found in {}. Read the file with read_file and copy the exact lines including indentation.{hint}",
                relative_to_root(&path, ctx.root())
            )));
        }
        if matches > 1 && !args.replace_all {
            return Err(ToolError::EditNotUnique { path, matches });
        }
        ctx.approve_with_args(
            self.name(),
            "edit",
            Some(&path),
            &format!("Replace {matches} occurrence(s) in {}", path.display()),
            true,
            Some(json!({
                "file_path": relative_to_root(&path, ctx.root()),
                "old_string": args.old_string,
                "new_string": args.new_string,
                "replace_all": args.replace_all,
            })),
        )
        .await?;
        let after = if args.replace_all {
            before.replace(&args.old_string, &args.new_string)
        } else {
            before.replacen(&args.old_string, &args.new_string, 1)
        };
        atomic_write(&path, after.as_bytes()).await?;
        let display_path = relative_to_root(&path, ctx.root());
        let content = if args.replace_all {
            format!(
                "The file {display_path} has been updated. All occurrences were successfully replaced."
            )
        } else {
            format!("The file {display_path} has been updated successfully.")
        };
        Ok(ToolOutput::new(
            json!({ "path": display_path, "matches": matches, "replaceAll": args.replace_all }),
            content,
        ))
    }
}

pub struct ListDirectoryTool;

impl ListDirectoryTool {
    pub fn new() -> Self {
        Self
    }
}

impl Default for ListDirectoryTool {
    fn default() -> Self {
        Self::new()
    }
}

#[async_trait]
impl Tool for ListDirectoryTool {
    fn name(&self) -> &str {
        "list_directory"
    }

    fn description(&self) -> &str {
        "List directory entries, optionally recursively. The .git directory is ignored by default."
    }

    fn input_schema(&self) -> Value {
        json!({
            "type": "object",
            "additionalProperties": false,
            "properties": {
                "path": { "type": "string", "description": "Directory to list. Defaults to the working root." },
                "recursive": { "type": "boolean", "description": "Descend into subdirectories. Defaults to false." },
                "max_results": { "type": "integer", "minimum": 1, "description": "Maximum entries to return." }
            }
        })
    }

    async fn call(&self, args: Value, ctx: &ToolContext) -> Result<ToolOutput> {
        let args: ListArgs = parse_args(args)?;
        let requested = args.path.unwrap_or_else(|| ".".into());
        let root =
            resolve_existing(Path::new(&requested), ctx.root(), ctx.allows_outside_root()).await?;
        if !tokio::fs::metadata(&root)
            .await
            .map_err(|source| crate::error::io_error(&root, source))?
            .is_dir()
        {
            return Err(ToolError::InvalidArguments(format!(
                "not a directory: {}",
                root.display()
            )));
        }
        let max_results = args.max_results.unwrap_or(ctx.limits().max_search_results);
        let walker = walkdir::WalkDir::new(&root)
            .follow_links(false)
            .max_depth(if args.recursive { usize::MAX } else { 1 });
        let mut entries = Vec::new();
        let mut truncated = false;
        for entry in walker {
            let entry = entry.map_err(|error| {
                let detail = error.to_string();
                ToolError::Io {
                    path: root.clone(),
                    source: error
                        .into_io_error()
                        .unwrap_or_else(|| std::io::Error::other(detail)),
                }
            })?;
            if entry.path() == root {
                continue;
            }
            if entry.file_name().to_string_lossy() == ".git" && entry.file_type().is_dir() {
                continue;
            }
            if entry.file_type().is_symlink() {
                return Err(ToolError::SymlinkTraversal(entry.path().to_path_buf()));
            }
            if entries.len() >= max_results {
                truncated = true;
                break;
            }
            let metadata = entry.metadata().map_err(|source| {
                let detail = source.to_string();
                let io_error = source
                    .into_io_error()
                    .unwrap_or_else(|| std::io::Error::other(detail));
                crate::error::io_error(entry.path(), io_error)
            })?;
            entries.push(json!({
                "path": relative_to_root(entry.path(), ctx.root()),
                "type": if metadata.is_dir() { "directory" } else { "file" },
                "size": if metadata.is_file() { metadata.len() } else { 0 },
            }));
        }
        entries.sort_by(|left, right| {
            let left_path = left.get("path").and_then(Value::as_str).unwrap_or_default();
            let right_path = right
                .get("path")
                .and_then(Value::as_str)
                .unwrap_or_default();
            left_path.cmp(right_path)
        });
        let content = if entries.is_empty() {
            "No entries found".to_owned()
        } else {
            entries
                .iter()
                .map(|entry| {
                    let path = entry
                        .get("path")
                        .and_then(Value::as_str)
                        .unwrap_or_default();
                    let kind = entry
                        .get("type")
                        .and_then(Value::as_str)
                        .unwrap_or_default();
                    format!("{kind}\t{path}")
                })
                .collect::<Vec<_>>()
                .join("\n")
        };
        Ok(ToolOutput::new(
            json!({ "path": relative_to_root(&root, ctx.root()), "entries": entries, "truncated": truncated }),
            content,
        ))
    }
}

pub struct CreateDirectoryTool;

impl CreateDirectoryTool {
    pub fn new() -> Self {
        Self
    }
}

impl Default for CreateDirectoryTool {
    fn default() -> Self {
        Self::new()
    }
}

#[async_trait]
impl Tool for CreateDirectoryTool {
    fn name(&self) -> &str {
        "create_directory"
    }

    fn description(&self) -> &str {
        "Create a directory, optionally including missing parents."
    }

    fn input_schema(&self) -> Value {
        json!({
            "type": "object",
            "additionalProperties": false,
            "required": ["path"],
            "properties": {
                "path": { "type": "string", "description": "Directory path to create." },
                "recursive": { "type": "boolean", "description": "Create missing parents. Defaults to true." }
            }
        })
    }

    async fn call(&self, args: Value, ctx: &ToolContext) -> Result<ToolOutput> {
        let args: CreateDirectoryArgs = parse_args(args)?;
        let path =
            resolve_for_write(Path::new(&args.path), ctx.root(), ctx.allows_outside_root()).await?;
        ctx.approve_with_args(
            self.name(),
            "create_directory",
            Some(&path),
            &format!("Create directory {}", path.display()),
            true,
            Some(json!({
                "path": relative_to_root(&path, ctx.root()),
                "recursive": args.recursive,
            })),
        )
        .await?;
        if args.recursive {
            tokio::fs::create_dir_all(&path)
                .await
                .map_err(|source| crate::error::io_error(&path, source))?;
        } else {
            tokio::fs::create_dir(&path)
                .await
                .map_err(|source| crate::error::io_error(&path, source))?;
        }
        let display_path = relative_to_root(&path, ctx.root());
        Ok(ToolOutput::new(
            json!({ "path": display_path, "created": true }),
            format!("Created directory {display_path}"),
        ))
    }
}

pub struct MoveFileTool;

impl MoveFileTool {
    pub fn new() -> Self {
        Self
    }
}

impl Default for MoveFileTool {
    fn default() -> Self {
        Self::new()
    }
}

#[async_trait]
impl Tool for MoveFileTool {
    fn name(&self) -> &str {
        "move_file"
    }

    fn description(&self) -> &str {
        "Move or rename a file or directory."
    }

    fn input_schema(&self) -> Value {
        json!({
            "type": "object",
            "additionalProperties": false,
            "required": ["source", "destination"],
            "properties": {
                "source": { "type": "string", "description": "Existing source path." },
                "destination": { "type": "string", "description": "Destination path." }
            }
        })
    }

    async fn call(&self, args: Value, ctx: &ToolContext) -> Result<ToolOutput> {
        let args: MoveArgs = parse_args(args)?;
        let source = resolve_existing(
            Path::new(&args.source),
            ctx.root(),
            ctx.allows_outside_root(),
        )
        .await?;
        let destination = resolve_for_write(
            Path::new(&args.destination),
            ctx.root(),
            ctx.allows_outside_root(),
        )
        .await?;
        ctx.approve_with_args(
            self.name(),
            "move",
            Some(&source),
            &format!("Move {} to {}", source.display(), destination.display()),
            true,
            Some(json!({
                "source": relative_to_root(&source, ctx.root()),
                "destination": relative_to_root(&destination, ctx.root()),
            })),
        )
        .await?;
        tokio::fs::rename(&source, &destination)
            .await
            .map_err(|error| crate::error::io_error(&source, error))?;
        Ok(ToolOutput::new(
            json!({ "source": relative_to_root(&source, ctx.root()), "destination": relative_to_root(&destination, ctx.root()) }),
            format!(
                "Moved {} to {}",
                relative_to_root(&source, ctx.root()),
                relative_to_root(&destination, ctx.root())
            ),
        ))
    }
}

pub struct DeleteFileTool;

impl DeleteFileTool {
    pub fn new() -> Self {
        Self
    }
}

impl Default for DeleteFileTool {
    fn default() -> Self {
        Self::new()
    }
}

#[async_trait]
impl Tool for DeleteFileTool {
    fn name(&self) -> &str {
        "delete_file"
    }

    fn description(&self) -> &str {
        "Delete a file. Destructive operations require approval."
    }

    fn input_schema(&self) -> Value {
        json!({
            "type": "object",
            "additionalProperties": false,
            "required": ["path"],
            "properties": {
                "path": { "type": "string", "description": "File to delete." }
            }
        })
    }

    async fn call(&self, args: Value, ctx: &ToolContext) -> Result<ToolOutput> {
        let args: DeleteArgs = parse_args(args)?;
        let path =
            resolve_existing(Path::new(&args.path), ctx.root(), ctx.allows_outside_root()).await?;
        let metadata = tokio::fs::metadata(&path)
            .await
            .map_err(|source| crate::error::io_error(&path, source))?;
        if !metadata.is_file() {
            return Err(ToolError::InvalidArguments(format!(
                "not a regular file: {}",
                path.display()
            )));
        }
        ctx.approve_with_args(
            self.name(),
            "delete",
            Some(&path),
            &format!("Delete {}", path.display()),
            true,
            Some(json!({
                "path": relative_to_root(&path, ctx.root()),
            })),
        )
        .await?;
        tokio::fs::remove_file(&path)
            .await
            .map_err(|source| crate::error::io_error(&path, source))?;
        let display_path = relative_to_root(&path, ctx.root());
        Ok(ToolOutput::new(
            json!({ "path": display_path, "deleted": true }),
            format!("Deleted {display_path}"),
        ))
    }
}

fn default_true() -> bool {
    true
}

fn parse_args<T: for<'de> Deserialize<'de>>(args: Value) -> Result<T> {
    serde_json::from_value(args).map_err(|error| ToolError::InvalidArguments(error.to_string()))
}

fn decode_bytes(bytes: &[u8], encoding: &str) -> Result<String> {
    match encoding.to_ascii_lowercase().replace('_', "-").as_str() {
        "utf-8" | "utf8" => String::from_utf8(bytes.to_vec())
            .map_err(|error| ToolError::InvalidArguments(format!("invalid UTF-8: {error}"))),
        "utf-16le" | "utf16le" => Ok(String::from_utf16_lossy(
            &bytes
                .chunks_exact(2)
                .map(|chunk| u16::from_le_bytes([chunk[0], chunk[1]]))
                .collect::<Vec<_>>(),
        )),
        "latin1" | "iso-8859-1" => Ok(bytes.iter().map(|byte| char::from(*byte)).collect()),
        other => Err(ToolError::InvalidArguments(format!(
            "unsupported encoding: {other}"
        ))),
    }
}

async fn atomic_write(path: &Path, content: &[u8]) -> Result<()> {
    let parent = path
        .parent()
        .ok_or_else(|| ToolError::NotFound(path.to_path_buf()))?;
    tokio::fs::create_dir_all(parent)
        .await
        .map_err(|source| crate::error::io_error(parent, source))?;
    let unique = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|error| ToolError::Io {
            path: path.to_path_buf(),
            source: std::io::Error::other(error),
        })?
        .as_nanos();
    let temp = parent.join(format!(
        ".novidia-tools-{}-{unique}.tmp",
        std::process::id()
    ));
    let mut file = match tokio::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&temp)
        .await
    {
        Ok(file) => file,
        Err(source) => return Err(crate::error::io_error(&temp, source)),
    };
    if let Err(source) = file.write_all(content).await {
        let _ = tokio::fs::remove_file(&temp).await;
        return Err(crate::error::io_error(&temp, source));
    }
    if let Err(source) = file.sync_all().await {
        let _ = tokio::fs::remove_file(&temp).await;
        return Err(crate::error::io_error(&temp, source));
    }
    drop(file);
    if let Err(source) = tokio::fs::rename(&temp, path).await {
        let _ = tokio::fs::remove_file(&temp).await;
        return Err(crate::error::io_error(path, source));
    }
    Ok(())
}

fn find_closest_line_hint(content: &str, old_string: &str) -> Option<usize> {
    let first_non_empty = old_string
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())?;
    content
        .lines()
        .enumerate()
        .find(|(_, line)| line.trim() == first_non_empty)
        .map(|(index, _)| index + 1)
}
