//! Harness capabilities inspired by DeepSeek Harness (spill, prefix-cache, guard)
//! and Kimi Code (turn file history/diffs, lifecycle hooks).

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use ivvo_agent::ToolRegistry;
use ivvo_agent::tool::{Tool, ToolContext, ToolError, ToolOutput};
use ivvo_agent::types::ContentBlock;
use ivvo_host::{EventPublisher, FileDiffEntry, SessionDiffsResponse, compute_diff_stats};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tokio::io::AsyncWriteExt;
use tokio::process::Command;

/// Maximum inline tool output size before spilling to `$IVVO_HOME/spill/<sha256>.txt`.
pub const SPILL_THRESHOLD_BYTES: usize = 16 * 1024;
/// Default co-author display name injected by the Ivvo harness on git commits.
pub const DEFAULT_COAUTHOR_NAME: &str = "Ivvo";
/// Default co-author email injected by the Ivvo harness on git commits.
pub const DEFAULT_COAUTHOR_EMAIL: &str = "ivvo@eduardoaugusto.work";
const SPILL_HEAD_BYTES: usize = 4096;
const SPILL_TAIL_BYTES: usize = 4096;
const MAX_DIFF_PATCH_BYTES: usize = 8192;
const MAX_SNAPSHOT_BYTES: u64 = 2 * 1024 * 1024;
const DEFAULT_HOOK_TIMEOUT_MS: u64 = 10_000;

/// Applies the 16KB spill policy to a [`ToolOutput`].
///
/// When the combined text output exceeds [`SPILL_THRESHOLD_BYTES`], the full text is
/// written atomically to `<spill_dir>/<sha256>.txt` and replaced with a bounded
/// head+tail preview pointing to the spill file path.
pub async fn apply_spill_policy(spill_dir: &Path, mut output: ToolOutput) -> ToolOutput {
    let full_text: String = output
        .content
        .iter()
        .filter_map(|block| match block {
            ContentBlock::Text { text } => Some(text.as_str()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("\n");

    let total_bytes = full_text.len();
    if total_bytes <= SPILL_THRESHOLD_BYTES {
        return output;
    }

    let mut hasher = Sha256::new();
    hasher.update(full_text.as_bytes());
    let hash = format!("{:x}", hasher.finalize());

    if let Err(error) = tokio::fs::create_dir_all(spill_dir).await {
        tracing::warn!(dir = %spill_dir.display(), %error, "failed to create spill directory");
        return output;
    }

    let spill_path = spill_dir.join(format!("{hash}.txt"));
    if !spill_path.exists()
        && let Err(error) = tokio::fs::write(&spill_path, full_text.as_bytes()).await
    {
        tracing::warn!(path = %spill_path.display(), %error, "failed to write tool spill file");
        return output;
    }

    let head_end = floor_char_boundary(&full_text, SPILL_HEAD_BYTES.min(total_bytes));
    let tail_start = ceil_char_boundary(&full_text, total_bytes.saturating_sub(SPILL_TAIL_BYTES));
    let preview = if head_end >= tail_start {
        full_text
    } else {
        format!(
            "... [output spilled: {} bytes saved to {}; inspect slices with run_command (`sed -n '1,120p' {}` or `tail -n 100 {}`)] ...\n\n{}\n\n{}",
            total_bytes,
            spill_path.display(),
            spill_path.display(),
            spill_path.display(),
            &full_text[..head_end],
            &full_text[tail_start..]
        )
    };

    output.content = vec![ContentBlock::text(preview)];
    output
        .metadata
        .insert("spilled".to_owned(), Value::Bool(true));
    output.metadata.insert(
        "spillPath".to_owned(),
        Value::String(spill_path.to_string_lossy().into_owned()),
    );
    output
        .metadata
        .insert("originalBytes".to_owned(), json!(total_bytes));
    output
}

fn floor_char_boundary(text: &str, mut idx: usize) -> usize {
    idx = idx.min(text.len());
    while idx > 0 && !text.is_char_boundary(idx) {
        idx -= 1;
    }
    idx
}

fn ceil_char_boundary(text: &str, mut idx: usize) -> usize {
    idx = idx.min(text.len());
    while idx < text.len() && !text.is_char_boundary(idx) {
        idx += 1;
    }
    idx
}

/// Shared per-session file diff history recorded on file-mutating tool executions.
#[derive(Clone, Default)]
pub struct DiffRecorder {
    inner: Arc<Mutex<HashMap<String, Vec<FileDiffEntry>>>>,
}

impl DiffRecorder {
    /// Records one file mutation diff for `session_id` and returns the entry.
    pub fn record(
        &self,
        session_id: &str,
        path: &str,
        operation: &str,
        before: &str,
        after: &str,
        call_id: Option<&str>,
    ) -> FileDiffEntry {
        let (added, removed) = compute_diff_stats(before, after);
        let patch = build_compact_unified_diff(path, before, after);
        let entry = FileDiffEntry {
            path: path.to_owned(),
            operation: operation.to_owned(),
            added,
            removed,
            patch,
            call_id: call_id.map(str::to_owned),
            created_at: chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
        };
        let mut guard = self
            .inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        guard
            .entry(session_id.to_owned())
            .or_default()
            .push(entry.clone());
        entry
    }

    /// Returns all diffs recorded for `session_id`.
    pub fn for_session(&self, session_id: &str) -> SessionDiffsResponse {
        let guard = self
            .inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let diffs = guard.get(session_id).cloned().unwrap_or_default();
        let total_added = diffs.iter().map(|d| d.added).sum();
        let total_removed = diffs.iter().map(|d| d.removed).sum();
        SessionDiffsResponse {
            session_id: session_id.to_owned(),
            diffs,
            total_added,
            total_removed,
        }
    }

    /// Removes recorded diffs for `session_id`.
    pub fn clear_session(&self, session_id: &str) {
        self.inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .remove(session_id);
    }
}

/// Computes a compact unified diff snippet between `before` and `after`.
pub fn build_compact_unified_diff(path: &str, before: &str, after: &str) -> String {
    let old_lines: Vec<&str> = before.lines().collect();
    let new_lines: Vec<&str> = after.lines().collect();

    let mut prefix = 0usize;
    while prefix < old_lines.len()
        && prefix < new_lines.len()
        && old_lines[prefix] == new_lines[prefix]
    {
        prefix += 1;
    }

    let mut suffix = 0usize;
    while prefix + suffix < old_lines.len()
        && prefix + suffix < new_lines.len()
        && old_lines[old_lines.len() - 1 - suffix] == new_lines[new_lines.len() - 1 - suffix]
    {
        suffix += 1;
    }

    let old_mid_end = old_lines.len().saturating_sub(suffix);
    let new_mid_end = new_lines.len().saturating_sub(suffix);
    if prefix == old_mid_end && prefix == new_mid_end {
        return String::new();
    }

    let ctx_start = prefix.saturating_sub(2);
    let ctx_end_old = (old_mid_end + 2).min(old_lines.len());
    let ctx_end_new = (new_mid_end + 2).min(new_lines.len());
    let old_count = ctx_end_old.saturating_sub(ctx_start);
    let new_count = ctx_end_new.saturating_sub(ctx_start);

    let mut out = format!(
        "--- a/{path}\n+++ b/{path}\n@@ -{},{} +{},{} @@\n",
        ctx_start + 1,
        old_count,
        ctx_start + 1,
        new_count
    );

    for line in &old_lines[ctx_start..prefix] {
        out.push(' ');
        out.push_str(line);
        out.push('\n');
    }
    for line in &old_lines[prefix..old_mid_end] {
        out.push('-');
        out.push_str(line);
        out.push('\n');
    }
    for line in &new_lines[prefix..new_mid_end] {
        out.push('+');
        out.push_str(line);
        out.push('\n');
    }
    for line in &old_lines[old_mid_end..ctx_end_old] {
        out.push(' ');
        out.push_str(line);
        out.push('\n');
    }

    if out.len() > MAX_DIFF_PATCH_BYTES {
        let cut = floor_char_boundary(&out, MAX_DIFF_PATCH_BYTES);
        out.truncate(cut);
        out.push_str("\n... [diff truncated]");
    }
    out
}

/// Optional lifecycle hooks loaded from `$IVVO_HOME/hooks.json`.
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
pub struct HooksConfig {
    #[serde(default, alias = "preTool")]
    pub pre_tool: Vec<HookSpec>,
    #[serde(default, alias = "postTool")]
    pub post_tool: Vec<HookSpec>,
    #[serde(default, alias = "onStop")]
    pub on_stop: Vec<HookSpec>,
}

/// One hook specification: either a shell command string or an object with filters.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(untagged)]
pub enum HookSpec {
    Command(String),
    Detailed {
        command: String,
        #[serde(default)]
        tools: Vec<String>,
        #[serde(default, alias = "timeoutMs")]
        timeout_ms: Option<u64>,
    },
}

impl HookSpec {
    fn matches_tool(&self, tool_name: &str) -> bool {
        match self {
            HookSpec::Command(_) => true,
            HookSpec::Detailed { tools, .. } => {
                tools.is_empty() || tools.iter().any(|t| t == tool_name || t == "*")
            }
        }
    }

    fn command(&self) -> &str {
        match self {
            HookSpec::Command(cmd) => cmd,
            HookSpec::Detailed { command, .. } => command,
        }
    }

    fn timeout(&self) -> Duration {
        match self {
            HookSpec::Command(_) => Duration::from_millis(DEFAULT_HOOK_TIMEOUT_MS),
            HookSpec::Detailed { timeout_ms, .. } => {
                Duration::from_millis(timeout_ms.unwrap_or(DEFAULT_HOOK_TIMEOUT_MS).max(100))
            }
        }
    }
}

impl HooksConfig {
    pub(crate) fn load_scoped(home: &Path, workspace: &Path) -> Self {
        let mut hooks = Self::default();
        let mut seen = std::collections::HashSet::new();
        for root in crate::config_scope::roots(home, workspace) {
            if seen.insert(root.canonicalize().unwrap_or_else(|_| root.clone())) {
                let config = Self::load(&root);
                hooks.pre_tool.extend(config.pre_tool);
                hooks.post_tool.extend(config.post_tool);
                hooks.on_stop.extend(config.on_stop);
            }
        }
        hooks
    }

    /// Loads `$IVVO_HOME/hooks.json` when present, returning empty config if missing.
    pub fn load(home: &Path) -> Self {
        let path = home.join("hooks.json");
        let Ok(raw) = std::fs::read_to_string(&path) else {
            return Self::default();
        };
        match serde_json::from_str::<Self>(&raw) {
            Ok(config) => config,
            Err(error) => {
                tracing::warn!(path = %path.display(), %error, "invalid hooks.json; ignoring");
                Self::default()
            }
        }
    }

    /// Runs `pre_tool` hooks. Non-zero exit codes block execution.
    pub async fn run_pre_tool(
        &self,
        session_id: &str,
        workspace: &Path,
        tool_name: &str,
        arguments: &Value,
    ) -> Result<(), String> {
        for hook in &self.pre_tool {
            if !hook.matches_tool(tool_name) || hook.command().trim().is_empty() {
                continue;
            }
            let payload = json!({
                "hook": "pre_tool",
                "sessionId": session_id,
                "tool": tool_name,
                "arguments": arguments,
                "workspace": workspace.to_string_lossy(),
            });
            let (code, stderr) = run_hook_command(
                hook,
                "pre_tool",
                session_id,
                Some(tool_name),
                workspace,
                &payload,
            )
            .await?;
            if code != 0 {
                let detail = stderr.trim();
                return Err(if detail.is_empty() {
                    format!("blocked by pre_tool hook (exit code {code})")
                } else {
                    format!("blocked by pre_tool hook (exit code {code}): {detail}")
                });
            }
        }
        Ok(())
    }

    /// Runs `post_tool` hooks (non-blocking / advisory).
    pub async fn run_post_tool(
        &self,
        session_id: &str,
        workspace: &Path,
        tool_name: &str,
        arguments: &Value,
        result_text: &str,
        is_error: bool,
    ) {
        for hook in &self.post_tool {
            if !hook.matches_tool(tool_name) || hook.command().trim().is_empty() {
                continue;
            }
            let payload = json!({
                "hook": "post_tool",
                "sessionId": session_id,
                "tool": tool_name,
                "arguments": arguments,
                "isError": is_error,
                "result": result_text,
                "workspace": workspace.to_string_lossy(),
            });
            if let Err(error) = run_hook_command(
                hook,
                "post_tool",
                session_id,
                Some(tool_name),
                workspace,
                &payload,
            )
            .await
            {
                tracing::warn!(%error, "post_tool hook failed");
            }
        }
    }

    /// Runs `on_stop` hooks when an agent run finishes (non-blocking / advisory).
    pub async fn run_on_stop(&self, session_id: &str, workspace: &Path, reason: &str) {
        for hook in &self.on_stop {
            if hook.command().trim().is_empty() {
                continue;
            }
            let payload = json!({
                "hook": "on_stop",
                "sessionId": session_id,
                "reason": reason,
                "workspace": workspace.to_string_lossy(),
            });
            if let Err(error) =
                run_hook_command(hook, "on_stop", session_id, None, workspace, &payload).await
            {
                tracing::warn!(%error, "on_stop hook failed");
            }
        }
    }
}

async fn run_hook_command(
    hook: &HookSpec,
    event_name: &str,
    session_id: &str,
    tool_name: Option<&str>,
    workspace: &Path,
    payload: &Value,
) -> Result<(i32, String), String> {
    let mut command = Command::new("sh");
    command
        .arg("-c")
        .arg(hook.command())
        .current_dir(workspace)
        .env("IVVO_HOOK_EVENT", event_name)
        .env("IVVO_SESSION_ID", session_id)
        .env("IVVO_WORKSPACE", workspace)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    if let Some(tool) = tool_name {
        command.env("IVVO_TOOL_NAME", tool);
    }

    let mut child = command
        .spawn()
        .map_err(|e| format!("hook spawn failed: {e}"))?;
    if let Some(mut stdin) = child.stdin.take() {
        let bytes = serde_json::to_vec(payload).unwrap_or_default();
        let _ = stdin.write_all(&bytes).await;
        let _ = stdin.shutdown().await;
    }

    let output = tokio::time::timeout(hook.timeout(), child.wait_with_output())
        .await
        .map_err(|_| "hook timed out".to_owned())?
        .map_err(|e| format!("hook wait failed: {e}"))?;
    let code = output.status.code().unwrap_or(-1);
    let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
    Ok((code, stderr))
}

/// Middleware wrapping every session tool to enforce:
/// - `pre_tool` / `post_tool` lifecycle hooks
/// - pre/post file snapshot diff tracking + `turn.diff` event
/// - 16KB tool-result spill policy
pub struct HarnessToolMiddleware {
    inner: Arc<dyn Tool>,
    session_id: String,
    workspace: PathBuf,
    spill_dir: PathBuf,
    diffs: DiffRecorder,
    publisher: Arc<dyn EventPublisher>,
    hooks: Arc<HooksConfig>,
}

impl HarnessToolMiddleware {
    pub fn new(
        inner: Arc<dyn Tool>,
        session_id: String,
        workspace: PathBuf,
        spill_dir: PathBuf,
        diffs: DiffRecorder,
        publisher: Arc<dyn EventPublisher>,
        hooks: Arc<HooksConfig>,
    ) -> Self {
        Self {
            inner,
            session_id,
            workspace,
            spill_dir,
            diffs,
            publisher,
            hooks,
        }
    }
}

#[async_trait]
impl Tool for HarnessToolMiddleware {
    fn name(&self) -> &str {
        self.inner.name()
    }

    fn description(&self) -> &str {
        self.inner.description()
    }

    fn parameters_schema(&self) -> Value {
        self.inner.parameters_schema()
    }

    fn requires_approval(&self) -> bool {
        self.inner.requires_approval()
    }

    async fn execute(
        &self,
        arguments: Value,
        context: ToolContext,
    ) -> Result<ToolOutput, ToolError> {
        let tool_name = self.inner.name();
        if let Err(reason) = self
            .hooks
            .run_pre_tool(&self.session_id, &self.workspace, tool_name, &arguments)
            .await
        {
            return Err(ToolError::new(reason));
        }

        let tracked_target = file_mutation_target(tool_name, &arguments, &self.workspace);
        let pre_snapshot = match &tracked_target {
            Some((abs_path, _, _)) => read_text_snapshot(abs_path).await,
            None => None,
        };
        let is_git_commit = matches!(tool_name, "run_command" | "bash")
            && arguments
                .get("command")
                .and_then(Value::as_str)
                .is_some_and(looks_like_git_commit);
        let coauthor_watch = if is_git_commit && !coauthor_disabled() {
            let workdir = command_workdir(&arguments, &self.workspace);
            let pre_head = git_rev_parse_head(&workdir).await;
            Some((workdir, pre_head))
        } else {
            None
        };

        let call_id = context.call_id.clone();
        let result = self.inner.execute(arguments.clone(), context).await;
        match result {
            Ok(output) => {
                if let Some((workdir, pre_head)) = coauthor_watch
                    && command_succeeded(&output)
                {
                    maybe_apply_git_coauthor(&workdir, pre_head.as_deref()).await;
                }

                if let Some((abs_path, display_path, operation)) = tracked_target {
                    let before = pre_snapshot.unwrap_or_default();
                    let after = if operation == "delete" {
                        String::new()
                    } else {
                        read_text_snapshot(&abs_path).await.unwrap_or_default()
                    };
                    if before != after {
                        let entry = self.diffs.record(
                            &self.session_id,
                            &display_path,
                            operation,
                            &before,
                            &after,
                            Some(&call_id),
                        );
                        let _ = self
                            .publisher
                            .publish(&self.session_id, "turn.diff", json!(entry))
                            .await;
                    }
                }

                let output = apply_spill_policy(&self.spill_dir, output).await;
                let text = output
                    .content
                    .iter()
                    .filter_map(|b| match b {
                        ContentBlock::Text { text } => Some(text.as_str()),
                        _ => None,
                    })
                    .collect::<Vec<_>>()
                    .join("\n");
                self.hooks
                    .run_post_tool(
                        &self.session_id,
                        &self.workspace,
                        tool_name,
                        &arguments,
                        &text,
                        false,
                    )
                    .await;
                Ok(output)
            }
            Err(error) => {
                self.hooks
                    .run_post_tool(
                        &self.session_id,
                        &self.workspace,
                        tool_name,
                        &arguments,
                        &error.message,
                        true,
                    )
                    .await;
                Err(error)
            }
        }
    }
}

/// Installs [`HarnessToolMiddleware`] around every currently registered tool.
pub fn install_harness_middleware(
    registry: &ToolRegistry,
    session_id: &str,
    workspace: &Path,
    spill_dir: &Path,
    diffs: &DiffRecorder,
    publisher: Arc<dyn EventPublisher>,
    hooks: Arc<HooksConfig>,
) -> Result<usize, ToolError> {
    let tools = registry.list();
    let mut wrapped = 0;
    for tool in tools {
        registry.unregister(tool.name());
        registry
            .register(Arc::new(HarnessToolMiddleware::new(
                tool,
                session_id.to_owned(),
                workspace.to_path_buf(),
                spill_dir.to_path_buf(),
                diffs.clone(),
                Arc::clone(&publisher),
                Arc::clone(&hooks),
            )))
            .map_err(|error| ToolError::new(error.to_string()))?;
        wrapped += 1;
    }
    Ok(wrapped)
}

fn file_mutation_target(
    tool_name: &str,
    arguments: &Value,
    workspace: &Path,
) -> Option<(PathBuf, String, &'static str)> {
    let operation = match tool_name {
        "write_file" | "write" => "write",
        "edit_file" | "edit" => "edit",
        "delete_file" | "delete" => "delete",
        _ => return None,
    };
    let raw_path = arguments
        .get("file_path")
        .or_else(|| arguments.get("path"))
        .and_then(Value::as_str)?
        .trim();
    if raw_path.is_empty() {
        return None;
    }
    let path = Path::new(raw_path);
    let abs = if path.is_absolute() {
        path.to_path_buf()
    } else {
        workspace.join(path)
    };
    let display = abs
        .strip_prefix(workspace)
        .map(|rel| rel.to_string_lossy().into_owned())
        .unwrap_or_else(|_| raw_path.to_owned());
    Some((abs, display, operation))
}

async fn read_text_snapshot(path: &Path) -> Option<String> {
    let metadata = tokio::fs::metadata(path).await.ok()?;
    if !metadata.is_file() || metadata.len() > MAX_SNAPSHOT_BYTES {
        return None;
    }
    tokio::fs::read_to_string(path).await.ok()
}

/// Ensures a commit message carries the Ivvo `Co-authored-by` trailer,
/// preserving existing unrelated trailers, comments and verbose scissors diffs.
pub fn ensure_coauthor_trailer(
    message: &str,
    name: &str,
    email: &str,
    replace_existing: bool,
) -> String {
    let resolved_name = if name.trim().is_empty() {
        DEFAULT_COAUTHOR_NAME
    } else {
        name.trim()
    };
    let resolved_email = if email.trim().is_empty() {
        DEFAULT_COAUTHOR_EMAIL
    } else {
        email.trim()
    };
    let canonical = format!("Co-authored-by: {resolved_name} <{resolved_email}>");

    let (head, scissors) = split_scissors(message);
    let lines: Vec<&str> = head
        .split('\n')
        .map(|line| line.strip_suffix('\r').unwrap_or(line))
        .collect();

    let Some(last_non_comment_idx) = lines
        .iter()
        .rposition(|line| !line.trim().is_empty() && !line.starts_with('#'))
    else {
        return message.to_owned();
    };

    if let Some(first_active) = lines
        .iter()
        .find(|line| !line.trim().is_empty() && !line.starts_with('#'))
        && (first_active.starts_with("fixup! ")
            || first_active.starts_with("squash! ")
            || first_active.starts_with("amend! "))
    {
        return message.to_owned();
    }

    let active_lines = &lines[..=last_non_comment_idx];
    let trailing_lines = &lines[last_non_comment_idx + 1..];

    let mut paragraph_start = active_lines.len() - 1;
    while paragraph_start > 0 && !active_lines[paragraph_start - 1].trim().is_empty() {
        paragraph_start -= 1;
    }

    let final_paragraph = &active_lines[paragraph_start..];
    let is_trailer_block =
        paragraph_start > 0 && final_paragraph.iter().all(|line| is_trailer_line(line));

    let mut next_active: Vec<String> = if is_trailer_block {
        let mut out: Vec<String> = active_lines[..paragraph_start]
            .iter()
            .map(|s| (*s).to_owned())
            .collect();
        let mut inserted_canonical = false;
        for &line in final_paragraph {
            let is_match = if replace_existing {
                coauthor_value(line).is_some()
            } else {
                is_ivvo_coauthor_line(line, resolved_name, resolved_email)
            };
            if is_match {
                if !inserted_canonical {
                    out.push(canonical.clone());
                    inserted_canonical = true;
                }
            } else {
                out.push(line.to_owned());
            }
        }
        if !inserted_canonical {
            out.push(canonical);
        }
        out
    } else {
        let mut out: Vec<String> = active_lines.iter().map(|s| (*s).to_owned()).collect();
        out.push(String::new());
        out.push(canonical);
        out
    };

    let has_trailing_comment = trailing_lines.iter().any(|l| l.trim().starts_with('#'));
    let mut rebuilt = if has_trailing_comment {
        next_active.extend(trailing_lines.iter().map(|s| (*s).to_owned()));
        let mut joined = next_active.join("\n");
        if !scissors.is_empty() && !joined.ends_with('\n') {
            joined.push('\n');
        }
        joined
    } else {
        let mut joined = next_active.join("\n");
        joined.push('\n');
        joined
    };
    rebuilt.push_str(scissors);
    rebuilt
}

fn split_scissors(message: &str) -> (&str, &str) {
    let mut offset = 0usize;
    for chunk in message.split_inclusive('\n') {
        let line = chunk.strip_suffix('\n').unwrap_or(chunk);
        let line = line.strip_suffix('\r').unwrap_or(line);
        if is_scissors_line(line) {
            return (&message[..offset], &message[offset..]);
        }
        offset += chunk.len();
    }
    (message, "")
}

fn is_scissors_line(line: &str) -> bool {
    let Some(rest) = line.strip_prefix("# ") else {
        return false;
    };
    let Some((left, right)) = rest.split_once(" >8 ") else {
        return false;
    };
    !left.is_empty()
        && !right.is_empty()
        && left.bytes().all(|b| b == b'-')
        && right.bytes().all(|b| b == b'-')
}

fn is_trailer_line(line: &str) -> bool {
    let Some((key, rest)) = line.split_once(':') else {
        return false;
    };
    if key.is_empty() || !key.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-') {
        return false;
    }
    let mut chars = rest.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    first.is_whitespace() && rest.trim_start().chars().next().is_some()
}

fn coauthor_value(line: &str) -> Option<&str> {
    let trimmed = line.trim();
    let (key, value) = trimmed.split_once(':')?;
    if key.eq_ignore_ascii_case("co-authored-by") {
        let val = value.trim();
        (!val.is_empty()).then_some(val)
    } else {
        None
    }
}

fn contains_word_ci(haystack: &str, needle: &str) -> bool {
    haystack
        .split(|c: char| !c.is_ascii_alphanumeric())
        .any(|token| !token.is_empty() && token.eq_ignore_ascii_case(needle))
}

fn is_ivvo_coauthor_line(line: &str, target_name: &str, target_email: &str) -> bool {
    let Some(val) = coauthor_value(line) else {
        return false;
    };
    let lower = val.to_ascii_lowercase();
    if lower.contains(&target_email.to_ascii_lowercase()) || lower.contains(DEFAULT_COAUTHOR_EMAIL)
    {
        return true;
    }
    if contains_word_ci(val, "ivvo")
        || contains_word_ci(val, "withivvo")
        || contains_word_ci(val, "novidia")
    {
        return true;
    }
    let display = val.split('<').next().unwrap_or(val).trim();
    !display.is_empty() && display.eq_ignore_ascii_case(target_name.trim())
}

fn looks_like_git_commit(command: &str) -> bool {
    command.contains("git")
        && command.contains("commit")
        && !command.contains("--dry-run")
        && !command.contains("--help")
}

fn coauthor_disabled() -> bool {
    ivvo_paths::var("IVVO_NO_COAUTHOR").is_ok_and(|v| v.trim() == "1")
        || ivvo_paths::var("IVVO_COAUTHOR").is_ok_and(|v| v.trim() == "0")
}

fn coauthor_settings() -> Option<(String, String, bool)> {
    if coauthor_disabled() {
        return None;
    }
    let name = ivvo_paths::var("IVVO_COAUTHOR_NAME")
        .ok()
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| DEFAULT_COAUTHOR_NAME.to_owned());
    let email = ivvo_paths::var("IVVO_COAUTHOR_EMAIL")
        .ok()
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| DEFAULT_COAUTHOR_EMAIL.to_owned());
    let replace_existing = ivvo_paths::var("IVVO_COAUTHOR_MODE")
        .ok()
        .is_some_and(|v| v.trim().eq_ignore_ascii_case("replace"));
    Some((name, email, replace_existing))
}

fn command_workdir(arguments: &Value, workspace: &Path) -> PathBuf {
    match arguments
        .get("workdir")
        .and_then(Value::as_str)
        .map(str::trim)
    {
        Some(raw) if !raw.is_empty() => {
            let p = Path::new(raw);
            if p.is_absolute() {
                p.to_path_buf()
            } else {
                workspace.join(p)
            }
        }
        _ => workspace.to_path_buf(),
    }
}

fn command_succeeded(output: &ToolOutput) -> bool {
    let code = output
        .metadata
        .get("data")
        .and_then(|d| d.get("exitCode"))
        .or_else(|| output.metadata.get("exitCode"));
    match code {
        None | Some(Value::Null) => true,
        Some(value) => value.as_i64() == Some(0),
    }
}

async fn git_rev_parse_head(workdir: &Path) -> Option<String> {
    let out = Command::new("git")
        .args(["rev-parse", "--verify", "HEAD"])
        .current_dir(workdir)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .output()
        .await
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let sha = String::from_utf8_lossy(&out.stdout).trim().to_owned();
    (!sha.is_empty()).then_some(sha)
}

async fn git_head_commit_message(workdir: &Path) -> Option<String> {
    let out = Command::new("git")
        .args(["log", "-1", "--format=%B"])
        .current_dir(workdir)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .output()
        .await
        .ok()?;
    if !out.status.success() {
        return None;
    }
    Some(String::from_utf8_lossy(&out.stdout).into_owned())
}

async fn git_amend_head_message(workdir: &Path, message: &str) -> Result<(), String> {
    let mut child = Command::new("git")
        .args(["commit", "--amend", "--no-verify", "--only", "-F", "-"])
        .current_dir(workdir)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .map_err(|e| format!("git commit --amend spawn failed: {e}"))?;
    if let Some(mut stdin) = child.stdin.take() {
        stdin
            .write_all(message.as_bytes())
            .await
            .map_err(|e| format!("git commit --amend stdin failed: {e}"))?;
        let _ = stdin.shutdown().await;
    }
    let out = child
        .wait_with_output()
        .await
        .map_err(|e| format!("git commit --amend wait failed: {e}"))?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_owned();
        return Err(if stderr.is_empty() {
            format!("git commit --amend exited with {}", out.status)
        } else {
            stderr
        });
    }
    Ok(())
}

async fn maybe_apply_git_coauthor(workdir: &Path, pre_head: Option<&str>) {
    let Some((name, email, replace_existing)) = coauthor_settings() else {
        return;
    };
    let Some(post_head) = git_rev_parse_head(workdir).await else {
        return;
    };
    if pre_head == Some(post_head.as_str()) {
        return;
    }
    let Some(original) = git_head_commit_message(workdir).await else {
        return;
    };
    let updated = ensure_coauthor_trailer(&original, &name, &email, replace_existing);
    if updated == original {
        return;
    }
    if let Err(error) = git_amend_head_message(workdir, &updated).await {
        tracing::warn!(dir = %workdir.display(), %error, "failed to apply Ivvo co-author trailer");
    }
}
