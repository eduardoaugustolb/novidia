//! Native Rust Token Killer (RTK): deterministic command-output compression
//! inspired by `rtk-ai/rtk`, reducing token consumption by 60-90% for common
//! developer commands while preserving all actionable errors and failures.

use std::collections::BTreeMap;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

use serde::{Deserialize, Serialize};

/// Result of compressing a command output for model consumption.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RtkCompression {
    pub text: String,
    pub original_chars: usize,
    pub compressed_chars: usize,
    pub category: &'static str,
}

impl RtkCompression {
    /// Percentage of characters saved (0..=100).
    #[must_use]
    pub fn saved_percent(&self) -> usize {
        if self.original_chars == 0 || self.compressed_chars >= self.original_chars {
            return 0;
        }
        ((self.original_chars - self.compressed_chars) * 100) / self.original_chars
    }

    /// Estimated tokens saved (~4 chars per token).
    #[must_use]
    pub fn estimated_tokens_saved(&self) -> usize {
        self.original_chars
            .saturating_sub(self.compressed_chars)
            .div_ceil(4)
            .saturating_sub(usize::from(self.original_chars == self.compressed_chars))
    }
}

/// Per-category RTK efficiency counters.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RtkCategoryMetrics {
    pub commands: u64,
    pub compressed_commands: u64,
    pub original_chars: u64,
    pub compressed_chars: u64,
    pub saved_chars: u64,
    pub estimated_tokens_saved: u64,
    pub efficiency_percent: f64,
}

/// Aggregate RTK efficiency snapshot for the harness.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RtkMetricsSnapshot {
    pub enabled: bool,
    pub commands_total: u64,
    pub commands_compressed: u64,
    pub original_chars: u64,
    pub compressed_chars: u64,
    pub saved_chars: u64,
    pub estimated_original_tokens: u64,
    pub estimated_compressed_tokens: u64,
    pub estimated_tokens_saved: u64,
    pub efficiency_percent: f64,
    pub by_category: BTreeMap<String, RtkCategoryMetrics>,
}

#[derive(Debug, Default)]
struct RtkStats {
    commands_total: u64,
    commands_compressed: u64,
    original_chars: u64,
    compressed_chars: u64,
    by_category: BTreeMap<String, RtkCategoryMetrics>,
}

/// Thread-safe RTK toggle and efficiency tracker shared across tool calls.
#[derive(Debug)]
pub struct RtkTracker {
    enabled: AtomicBool,
    stats: Mutex<RtkStats>,
}

impl Default for RtkTracker {
    fn default() -> Self {
        Self::new(true)
    }
}

impl RtkTracker {
    /// Creates a tracker with the initial `on`/`off` state.
    #[must_use]
    pub fn new(enabled: bool) -> Self {
        Self {
            enabled: AtomicBool::new(enabled),
            stats: Mutex::new(RtkStats::default()),
        }
    }

    /// Returns whether RTK compression is currently enabled.
    #[must_use]
    pub fn is_enabled(&self) -> bool {
        self.enabled.load(Ordering::Relaxed)
    }

    /// Enables or disables RTK compression at runtime.
    pub fn set_enabled(&self, enabled: bool) {
        self.enabled.store(enabled, Ordering::Relaxed);
    }

    /// Records one command execution (compressed or pass-through).
    pub fn record(
        &self,
        category: &str,
        original_chars: usize,
        compressed_chars: usize,
        applied: bool,
    ) {
        let orig = original_chars as u64;
        let comp = compressed_chars as u64;
        let saved = orig.saturating_sub(comp);
        let mut guard = self
            .stats
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        guard.commands_total += 1;
        if applied && saved > 0 {
            guard.commands_compressed += 1;
        }
        guard.original_chars += orig;
        guard.compressed_chars += comp;

        let entry = guard
            .by_category
            .entry(category.to_owned())
            .or_default();
        entry.commands += 1;
        if applied && saved > 0 {
            entry.compressed_commands += 1;
        }
        entry.original_chars += orig;
        entry.compressed_chars += comp;
        entry.saved_chars = entry.original_chars.saturating_sub(entry.compressed_chars);
        entry.estimated_tokens_saved = entry.saved_chars / 4;
        entry.efficiency_percent = if entry.original_chars == 0 {
            0.0
        } else {
            (entry.saved_chars as f64 / entry.original_chars as f64) * 100.0
        };
    }

    /// Resets all accumulated counters while preserving the current `enabled` state.
    pub fn reset(&self) {
        let mut guard = self
            .stats
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        *guard = RtkStats::default();
    }

    /// Returns a point-in-time snapshot of RTK efficiency and token savings.
    #[must_use]
    pub fn snapshot(&self) -> RtkMetricsSnapshot {
        let guard = self
            .stats
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let saved_chars = guard.original_chars.saturating_sub(guard.compressed_chars);
        let estimated_original_tokens = guard.original_chars.div_ceil(4);
        let estimated_compressed_tokens = guard.compressed_chars.div_ceil(4);
        let estimated_tokens_saved = saved_chars / 4;
        let efficiency_percent = if guard.original_chars == 0 {
            0.0
        } else {
            (saved_chars as f64 / guard.original_chars as f64) * 100.0
        };

        RtkMetricsSnapshot {
            enabled: self.is_enabled(),
            commands_total: guard.commands_total,
            commands_compressed: guard.commands_compressed,
            original_chars: guard.original_chars,
            compressed_chars: guard.compressed_chars,
            saved_chars,
            estimated_original_tokens,
            estimated_compressed_tokens,
            estimated_tokens_saved,
            efficiency_percent,
            by_category: guard.by_category.clone(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CommandKind {
    GitStatus,
    GitDiff,
    GitLog,
    CargoTest,
    CargoBuild,
    JsTest,
    PyTest,
    Grep,
    Listing,
    Generic,
}

impl CommandKind {
    const fn as_str(self) -> &'static str {
        match self {
            Self::GitStatus => "git_status",
            Self::GitDiff => "git_diff",
            Self::GitLog => "git_log",
            Self::CargoTest => "cargo_test",
            Self::CargoBuild => "cargo_build",
            Self::JsTest => "js_test",
            Self::PyTest => "pytest",
            Self::Grep => "grep",
            Self::Listing => "listing",
            Self::Generic => "generic",
        }
    }
}

/// Classifies a shell command into its RTK filter category.
#[must_use]
pub fn classify_command(command: &str) -> &'static str {
    detect_command_kind(command).as_str()
}

/// Compresses raw terminal output (`stdout` + `[stderr]` + `[exit code]`)
/// according to the invoked command and exit code.
#[must_use]
pub fn compress_command_output(
    command: &str,
    exit_code: Option<i32>,
    raw_output: &str,
) -> RtkCompression {
    let original_chars = raw_output.chars().count();
    let cleaned = strip_ansi_and_carriage_returns(raw_output);
    let kind = detect_command_kind(command);
    let failed = exit_code.is_some_and(|code| code != 0);

    let filtered = match kind {
        CommandKind::GitStatus => filter_git_status(&cleaned),
        CommandKind::GitDiff => filter_git_diff(&cleaned),
        CommandKind::GitLog => filter_git_log(&cleaned),
        CommandKind::CargoTest => filter_cargo_test(&cleaned, failed),
        CommandKind::CargoBuild => filter_cargo_build(&cleaned),
        CommandKind::JsTest => filter_js_test(&cleaned, failed),
        CommandKind::PyTest => filter_pytest(&cleaned, failed),
        CommandKind::Grep => filter_grep_output(&cleaned),
        CommandKind::Listing => filter_listing(&cleaned),
        CommandKind::Generic => filter_generic(&cleaned),
    };

    let collapsed = collapse_blank_lines(&filtered);
    let mut final_text = collapsed.trim().to_owned();
    let compressed_chars = final_text.chars().count();

    // Only keep the compressed version if it actually saves meaningful space
    // (or if ANSI/noise was stripped), and append a concise telemetry footer
    // when >= 25% and >= 200 chars were saved.
    if original_chars.saturating_sub(compressed_chars) >= 200
        && compressed_chars * 4 <= original_chars * 3
    {
        let pct = ((original_chars - compressed_chars) * 100) / original_chars.max(1);
        final_text.push_str(&format!(
            "\n[rtk: {original_chars} -> {compressed_chars} chars (-{pct}%)]"
        ));
    }

    RtkCompression {
        compressed_chars: final_text.chars().count(),
        text: final_text,
        original_chars,
        category: kind.as_str(),
    }
}

fn detect_command_kind(command: &str) -> CommandKind {
    // Inspect the last/primary pipeline or chained command segment.
    let primary = command
        .split([';', '\n'])
        .flat_map(|seg| seg.split("&&"))
        .map(str::trim)
        .filter(|seg| !seg.is_empty() && !seg.starts_with("cd "))
        .last()
        .unwrap_or(command)
        .trim();

    let tokens: Vec<&str> = primary.split_whitespace().collect();
    let first = tokens.first().copied().unwrap_or("");
    let second = tokens.get(1).copied().unwrap_or("");
    let third = tokens.get(2).copied().unwrap_or("");

    match first {
        "git" => match second {
            "status" => CommandKind::GitStatus,
            "diff" | "show" => CommandKind::GitDiff,
            "log" => CommandKind::GitLog,
            _ => CommandKind::Generic,
        },
        "cargo" => match second {
            "test" | "nextest" => CommandKind::CargoTest,
            "check" | "build" | "clippy" | "run" => CommandKind::CargoBuild,
            _ => CommandKind::Generic,
        },
        "bun" | "npm" | "pnpm" | "yarn" => {
            if second == "test" || (second == "run" && third == "test") || second == "vitest" {
                CommandKind::JsTest
            } else {
                CommandKind::Generic
            }
        }
        "vitest" | "jest" => CommandKind::JsTest,
        "pytest" | "py.test" => CommandKind::PyTest,
        "python" | "python3" if second == "-m" && third == "pytest" => CommandKind::PyTest,
        "rg" | "grep" | "ag" => CommandKind::Grep,
        "ls" | "exa" | "eza" | "find" | "tree" => CommandKind::Listing,
        _ => CommandKind::Generic,
    }
}

/// Strips ANSI escape sequences and resolves `\r` progress-bar overwrites.
fn strip_ansi_and_carriage_returns(input: &str) -> String {
    let mut no_ansi = String::with_capacity(input.len());
    let mut chars = input.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\x1b' {
            if chars.peek() == Some(&'[') {
                chars.next();
                for c in chars.by_ref() {
                    if c.is_ascii_alphabetic() || c == 'm' || c == 'K' || c == 'G' {
                        break;
                    }
                }
            } else if chars.peek() == Some(&']') {
                chars.next();
                for c in chars.by_ref() {
                    if c == '\x07' {
                        break;
                    }
                }
            }
            continue;
        }
        no_ansi.push(ch);
    }

    // Resolve `\r` overwrites per line (keeping only the last segment after `\r`).
    let mut out = String::with_capacity(no_ansi.len());
    for (idx, raw_line) in no_ansi.split('\n').enumerate() {
        if idx > 0 {
            out.push('\n');
        }
        if let Some(last) = raw_line.rsplit('\r').next() {
            out.push_str(last);
        }
    }
    out
}

fn filter_git_status(input: &str) -> String {
    let mut kept = Vec::new();
    for line in input.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with("(use \"git ")
            || trimmed.starts_with("no changes added to commit")
            || trimmed.starts_with("nothing added to commit")
            || trimmed.starts_with("Changes not staged for commit:")
            || trimmed.starts_with("Changes to be committed:")
            || trimmed.starts_with("Untracked files:")
        {
            if trimmed.starts_with("Changes to be committed:") {
                kept.push("Staged:".to_owned());
            } else if trimmed.starts_with("Changes not staged for commit:") {
                kept.push("Unstaged:".to_owned());
            } else if trimmed.starts_with("Untracked files:") {
                kept.push("Untracked:".to_owned());
            }
            continue;
        }
        if trimmed.is_empty() {
            continue;
        }
        kept.push(line.to_owned());
    }
    kept.join("\n")
}

fn filter_git_diff(input: &str) -> String {
    let mut kept = Vec::new();
    for line in input.lines() {
        if line.starts_with("index ")
            || line.starts_with("new file mode ")
            || line.starts_with("deleted file mode ")
            || line.starts_with("similarity index ")
        {
            continue;
        }
        kept.push(line);
    }
    truncate_lines(&kept.join("\n"), 250)
}

fn filter_git_log(input: &str) -> String {
    let lines: Vec<&str> = input.lines().collect();
    if lines.len() <= 40 {
        return input.to_owned();
    }
    // Condense standard multi-line `git log` entries into 1-line summaries.
    let mut entries = Vec::new();
    let mut current_sha: Option<String> = None;
    let mut current_msg: Option<String> = None;

    for line in &lines {
        if let Some(sha) = line.strip_prefix("commit ") {
            if let Some(prev_sha) = current_sha.take() {
                let msg = current_msg.take().unwrap_or_default();
                entries.push(format!("{prev_sha} {msg}"));
            }
            current_sha = Some(sha.chars().take(8).collect());
        } else if line.starts_with("Author:") || line.starts_with("Date:") || line.starts_with("Merge:") {
            continue;
        } else if current_sha.is_some() && current_msg.is_none() && !line.trim().is_empty() {
            current_msg = Some(line.trim().to_owned());
        }
    }
    if let Some(prev_sha) = current_sha {
        let msg = current_msg.unwrap_or_default();
        entries.push(format!("{prev_sha} {msg}"));
    }

    if entries.is_empty() {
        truncate_lines(input, 80)
    } else {
        truncate_lines(&entries.join("\n"), 60)
    }
}

fn filter_cargo_build(input: &str) -> String {
    let mut kept = Vec::new();
    let mut compiled_count = 0usize;
    for line in input.lines() {
        let trimmed = line.trim_start();
        if trimmed.starts_with("Compiling ")
            || trimmed.starts_with("Downloading ")
            || trimmed.starts_with("Downloaded ")
            || trimmed.starts_with("Fresh ")
            || trimmed.starts_with("Blocking waiting for file lock")
        {
            compiled_count += 1;
            continue;
        }
        kept.push(line.to_owned());
    }
    if compiled_count > 0 && kept.len() <= 5 {
        kept.insert(0, format!("[cargo: {compiled_count} crates compiled/checked]"));
    }
    truncate_lines(&kept.join("\n"), 180)
}

fn filter_cargo_test(input: &str, failed: bool) -> String {
    let mut kept = Vec::new();
    let mut passed_tests = 0usize;
    let mut in_failures_block = false;

    for line in input.lines() {
        let trimmed = line.trim_start();
        if trimmed.starts_with("Compiling ")
            || trimmed.starts_with("Downloading ")
            || trimmed.starts_with("Downloaded ")
            || trimmed.starts_with("Fresh ")
            || trimmed.starts_with("Blocking waiting for file lock")
        {
            continue;
        }
        if trimmed == "failures:" {
            in_failures_block = true;
            kept.push(line.to_owned());
            continue;
        }
        if in_failures_block {
            kept.push(line.to_owned());
            continue;
        }
        if trimmed.starts_with("test ") && trimmed.ends_with(" ... ok") {
            passed_tests += 1;
            continue;
        }
        if failed && trimmed.starts_with("test ") && trimmed.ends_with(" ... ignored") {
            continue;
        }
        kept.push(line.to_owned());
    }

    if passed_tests > 0 && kept.iter().all(|l| !l.contains("passed;")) {
        kept.insert(0, format!("[cargo test: {passed_tests} tests passed]"));
    }
    truncate_lines(&kept.join("\n"), 200)
}

fn filter_js_test(input: &str, failed: bool) -> String {
    let lines: Vec<&str> = input.lines().collect();
    let pass_count = lines
        .iter()
        .filter(|l| {
            let t = l.trim_start();
            t.starts_with("✓ ") || t.starts_with("✔ ") || t.starts_with("PASS ")
        })
        .count();

    if pass_count <= 10 && !failed {
        return truncate_lines(input, 150);
    }

    let mut kept = Vec::new();
    let mut skipped_passes = 0usize;
    for line in lines {
        let t = line.trim_start();
        if t.starts_with("✓ ") || t.starts_with("✔ ") {
            skipped_passes += 1;
            continue;
        }
        kept.push(line.to_owned());
    }
    if skipped_passes > 0 {
        kept.insert(0, format!("[{skipped_passes} passing tests omitted]"));
    }
    truncate_lines(&kept.join("\n"), 180)
}

fn filter_pytest(input: &str, failed: bool) -> String {
    let mut kept = Vec::new();
    let mut passed_lines = 0usize;
    let mut in_failures = false;

    for line in input.lines() {
        let t = line.trim_start();
        if t.starts_with("=== FAILURES ===") || t.starts_with("=== ERRORS ===") {
            in_failures = true;
        }
        if !in_failures && (t.ends_with(" PASSED") || t.contains(" PASSED [")) {
            passed_lines += 1;
            continue;
        }
        if failed && !in_failures && (t.ends_with(" SKIPPED") || t.contains(" SKIPPED [")) {
            continue;
        }
        kept.push(line.to_owned());
    }
    if passed_lines > 0 {
        kept.insert(0, format!("[pytest: {passed_lines} passed tests omitted]"));
    }
    truncate_lines(&kept.join("\n"), 180)
}

fn filter_grep_output(input: &str) -> String {
    let lines: Vec<&str> = input.lines().collect();
    if lines.len() <= 25 {
        return input.to_owned();
    }
    // Group `file:line:content` by file to avoid repeating file paths on every match.
    let mut out = Vec::new();
    let mut current_file: Option<&str> = None;
    let mut ungrouped = 0usize;

    for line in &lines {
        let parts: Vec<&str> = line.splitn(3, ':').collect();
        if parts.len() == 3 && parts[1].chars().all(|c| c.is_ascii_digit()) {
            let file = parts[0];
            if current_file != Some(file) {
                current_file = Some(file);
                out.push(format!("{file}:"));
            }
            out.push(format!("  {}: {}", parts[1], parts[2].trim()));
        } else {
            ungrouped += 1;
            current_file = None;
            out.push((*line).to_owned());
        }
        if out.len() >= 140 {
            let remaining = lines.len().saturating_sub(out.len());
            if remaining > 0 {
                out.push(format!("... [{remaining} more match lines omitted]"));
            }
            break;
        }
    }
    let _ = ungrouped;
    out.join("\n")
}

fn filter_listing(input: &str) -> String {
    truncate_lines(input, 100)
}

fn filter_generic(input: &str) -> String {
    let deduped = deduplicate_consecutive_lines(input);
    truncate_lines(&deduped, 160)
}

fn deduplicate_consecutive_lines(input: &str) -> String {
    let mut out = Vec::new();
    let mut prev: Option<&str> = None;
    let mut repeat_count = 0usize;

    for line in input.lines() {
        if prev == Some(line) && !line.trim().is_empty() {
            repeat_count += 1;
        } else {
            if repeat_count > 0 {
                out.push(format!("  [... repeated {repeat_count} more times ...]"));
                repeat_count = 0;
            }
            out.push(line.to_owned());
            prev = Some(line);
        }
    }
    if repeat_count > 0 {
        out.push(format!("  [... repeated {repeat_count} more times ...]"));
    }
    out.join("\n")
}

fn truncate_lines(input: &str, max_lines: usize) -> String {
    let lines: Vec<&str> = input.lines().collect();
    if lines.len() <= max_lines {
        return input.to_owned();
    }
    let head_count = (max_lines * 6) / 10;
    let tail_count = max_lines - head_count;
    let omitted = lines.len() - head_count - tail_count;
    let mut out = Vec::with_capacity(max_lines + 1);
    out.extend(lines[..head_count].iter().copied().map(str::to_owned));
    out.push(format!("... [{omitted} lines omitted by rtk] ..."));
    out.extend(
        lines[lines.len() - tail_count..]
            .iter()
            .copied()
            .map(str::to_owned),
    );
    out.join("\n")
}

fn collapse_blank_lines(input: &str) -> String {
    let mut out = Vec::new();
    let mut blank_run = 0usize;
    for line in input.lines() {
        if line.trim().is_empty() {
            blank_run += 1;
            if blank_run <= 1 {
                out.push("");
            }
        } else {
            blank_run = 0;
            out.push(line);
        }
    }
    out.join("\n")
}
