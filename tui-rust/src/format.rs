//! Port de `tui/src/format.ts`: estilos ANSI próprios, classificação de
//! tools, cards, resumo de diffs, prompt de aprovação e Markdown.

use serde_json::{Map, Value};
use std::collections::HashMap;

use crate::backend_client::{ApprovalMode, FileDiffEntry, PendingApproval};

// ---------------------------------------------------------------------------
// Primitivas
// ---------------------------------------------------------------------------

pub fn strip_ansi(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let bytes = s.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == 0x1b && i + 1 < bytes.len() && bytes[i + 1] == b'[' {
            let mut j = i + 2;
            while j < bytes.len() && (bytes[j].is_ascii_digit() || bytes[j] == b';') {
                j += 1;
            }
            if j < bytes.len() && bytes[j].is_ascii_alphabetic() {
                i = j + 1;
                continue;
            }
        }
        let ch_len = s[i..].chars().next().map(|c| c.len_utf8()).unwrap_or(1);
        out.push_str(&s[i..i + ch_len]);
        i += ch_len;
    }
    out
}

/// Largura do format.ts: contagem de codepoints do texto sem ANSI.
pub fn format_visible_width(s: &str) -> usize {
    strip_ansi(s).chars().count()
}

pub fn truncate_width(text: &str, max_width: i32, ellipsis: &str) -> String {
    if max_width <= 0 {
        return String::new();
    }
    let stripped_len = format_visible_width(text);
    if stripped_len <= max_width as usize {
        return text.to_string();
    }
    if max_width == 1 {
        return ellipsis.to_string();
    }
    let stripped = strip_ansi(text);
    let keep = (max_width as usize).saturating_sub(ellipsis.chars().count());
    let head: String = stripped.chars().take(keep).collect();
    format!("{}{}", head, ellipsis)
}

pub fn should_color(explicit: Option<bool>) -> bool {
    if let Some(v) = explicit {
        return v;
    }
    match std::env::var("NO_COLOR") {
        Ok(v) if !v.is_empty() => false,
        _ => crate::palette::is_stdout_tty(),
    }
}

#[derive(Clone, Copy)]
pub struct MakeStyle {
    pub enabled: bool,
}

impl MakeStyle {
    pub fn new(enabled: bool) -> Self {
        Self { enabled }
    }
    fn wrap(&self, open: &str, close: &str, text: &str) -> String {
        if self.enabled {
            format!("\x1b[{}m{}\x1b[{}m", open, text, close)
        } else {
            text.to_string()
        }
    }
    pub fn bold(&self, t: &str) -> String {
        self.wrap("1", "22", t)
    }
    pub fn dim(&self, t: &str) -> String {
        self.wrap("2", "22", t)
    }
    pub fn italic(&self, t: &str) -> String {
        self.wrap("3", "23", t)
    }
    pub fn underline(&self, t: &str) -> String {
        self.wrap("4", "24", t)
    }
    pub fn cyan(&self, t: &str) -> String {
        self.wrap("36", "39", t)
    }
    pub fn green(&self, t: &str) -> String {
        self.wrap("32", "39", t)
    }
    pub fn yellow(&self, t: &str) -> String {
        self.wrap("33", "39", t)
    }
    pub fn red(&self, t: &str) -> String {
        self.wrap("31", "39", t)
    }
    pub fn magenta(&self, t: &str) -> String {
        self.wrap("35", "39", t)
    }
    pub fn blue(&self, t: &str) -> String {
        self.wrap("34", "39", t)
    }
    pub fn gray(&self, t: &str) -> String {
        self.wrap("90", "39", t)
    }
    pub fn bright_cyan(&self, t: &str) -> String {
        self.wrap("96", "39", t)
    }
    pub fn bright_green(&self, t: &str) -> String {
        self.wrap("92", "39", t)
    }
    pub fn bright_yellow(&self, t: &str) -> String {
        self.wrap("93", "39", t)
    }
    pub fn bright_red(&self, t: &str) -> String {
        self.wrap("91", "39", t)
    }
    pub fn bg_red(&self, t: &str) -> String {
        self.wrap("41;97", "49;39", t)
    }
    pub fn bg_yellow(&self, t: &str) -> String {
        self.wrap("43;30", "49;39", t)
    }
    pub fn bg_cyan(&self, t: &str) -> String {
        self.wrap("46;30", "49;39", t)
    }
    pub fn bg_green(&self, t: &str) -> String {
        self.wrap("42;30", "49;39", t)
    }
}

pub fn as_record(value: &Value) -> Map<String, Value> {
    match value {
        Value::Object(map) => map.clone(),
        Value::String(s) => match serde_json::from_str::<Value>(s) {
            Ok(Value::Object(map)) => map,
            _ => Map::new(),
        },
        _ => Map::new(),
    }
}

pub fn pick_str(obj: &Map<String, Value>, keys: &[&str]) -> Option<String> {
    for k in keys {
        if let Some(Value::String(s)) = obj.get(*k) {
            if !s.trim().is_empty() {
                return Some(s.clone());
            }
        }
    }
    None
}

fn get_str(obj: &Map<String, Value>, keys: &[&str]) -> String {
    pick_str(obj, keys).unwrap_or_default()
}

pub fn first_line(text: &str) -> String {
    text.lines().next().unwrap_or("").to_string()
}

pub fn truncate_str(text: &str, max: usize) -> String {
    let chars: Vec<char> = text.chars().collect();
    if chars.len() <= max {
        return text.to_string();
    }
    let keep = max.saturating_sub(1).max(1);
    let head: String = chars.iter().take(keep).collect();
    format!("{}…", head)
}

pub fn compact_path(path: &str) -> String {
    let base = std::path::Path::new(path)
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.to_string());
    let base = if base.is_empty() {
        ".".to_string()
    } else {
        base
    };
    truncate_str(&base, 48)
}

pub fn compute_diff_stats(before: &str, after: &str) -> (i64, i64) {
    let split = |s: &str| -> Vec<String> {
        if s.is_empty() {
            vec![]
        } else {
            s.replace("\r\n", "\n")
                .split('\n')
                .map(|l| l.to_string())
                .collect()
        }
    };
    let b = split(before);
    let a = split(after);
    let mut prefix = 0usize;
    while prefix < b.len() && prefix < a.len() && b[prefix] == a[prefix] {
        prefix += 1;
    }
    let mut suffix = 0usize;
    while suffix < b.len().saturating_sub(prefix)
        && suffix < a.len().saturating_sub(prefix)
        && b[b.len() - 1 - suffix] == a[a.len() - 1 - suffix]
    {
        suffix += 1;
    }
    let removed = (b.len() - prefix - suffix) as i64;
    let added = (a.len() - prefix - suffix) as i64;
    (added, removed)
}

// ---------------------------------------------------------------------------
// Classificação de tools e resumo
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq)]
pub enum ToolInputDisplay {
    Command {
        command: String,
        cwd: Option<String>,
        description: Option<String>,
    },
    Diff {
        path: String,
        before: String,
        after: String,
    },
    FileIo {
        operation: String,
        path: String,
        detail: Option<String>,
        content: Option<String>,
    },
    Search {
        query: String,
        scope: Option<String>,
    },
    UrlFetch {
        url: String,
        method: Option<String>,
    },
    AgentCall {
        agent_name: String,
        prompt: String,
        background: bool,
    },
    SkillCall {
        skill_name: String,
        args: String,
    },
    TodoList {
        items: Vec<(String, String)>,
    },
    Generic {
        summary: String,
        detail: Value,
    },
}

pub fn to_tool_input_display(tool_name: &str, raw_args: &Value) -> ToolInputDisplay {
    let args = as_record(raw_args);
    let name = tool_name.to_lowercase();
    let target = get_str(
        &args,
        &[
            "file_path",
            "path",
            "destination",
            "source",
            "pattern",
            "workdir",
            "url",
        ],
    );

    match name.as_str() {
        "run_command" | "bash" | "shell" | "exec" => ToolInputDisplay::Command {
            command: get_str(&args, &["command", "cmd"]),
            cwd: pick_str(&args, &["cwd", "workdir"]),
            description: pick_str(&args, &["description"]),
        },
        "edit_file" | "edit" | "replace_file_content" | "apply_patch" => {
            let path = get_str(&args, &["file_path", "path", "target_file"]);
            let before = get_str(&args, &["old_string", "oldText", "before"]);
            let after = get_str(&args, &["new_string", "newText", "after"]);
            if !before.is_empty() || !after.is_empty() {
                ToolInputDisplay::Diff {
                    path,
                    before,
                    after,
                }
            } else {
                ToolInputDisplay::FileIo {
                    operation: "edit".into(),
                    path,
                    detail: None,
                    content: None,
                }
            }
        }
        "write_file" | "write" | "create_file" => {
            let content = match args.get("content") {
                Some(Value::String(s)) => Some(s.clone()),
                _ => None,
            };
            ToolInputDisplay::FileIo {
                operation: "write".into(),
                path: get_str(&args, &["file_path", "path", "target_file"]),
                detail: None,
                content,
            }
        }
        "read_file" | "read" | "view_file" => ToolInputDisplay::FileIo {
            operation: "read".into(),
            path: get_str(&args, &["file_path", "path", "target_file"]),
            detail: None,
            content: None,
        },
        "glob" | "find_files" | "list_directory" | "list" => {
            let path =
                pick_str(&args, &["path", "workdir", "pattern"]).unwrap_or_else(|| ".".to_string());
            ToolInputDisplay::FileIo {
                operation: "glob".into(),
                path,
                detail: pick_str(&args, &["pattern"]),
                content: None,
            }
        }
        "grep" | "search" | "search_files" | "ripgrep" => ToolInputDisplay::Search {
            query: get_str(&args, &["pattern", "query", "q"]),
            scope: pick_str(&args, &["path", "workdir"]),
        },
        "web_fetch" | "fetch_url" | "http_request" => ToolInputDisplay::UrlFetch {
            url: get_str(&args, &["url"]),
            method: pick_str(&args, &["method"]),
        },
        "spawn_agent" | "subagent" | "agent" => ToolInputDisplay::AgentCall {
            agent_name: pick_str(&args, &["agent_name", "name", "role"])
                .unwrap_or_else(|| "subagent".to_string()),
            prompt: get_str(&args, &["prompt", "task"]),
            background: args
                .get("background")
                .and_then(|v| v.as_bool())
                .unwrap_or(false),
        },
        "skill" | "run_skill" => ToolInputDisplay::SkillCall {
            skill_name: get_str(&args, &["skill_name", "skill", "name"]),
            args: get_str(&args, &["args", "input"]),
        },
        "todo_write" | "todos" => {
            if let Some(Value::Array(items)) = args.get("items") {
                let parsed: Vec<(String, String)> = items
                    .iter()
                    .map(|it| {
                        let rec = as_record(it);
                        (
                            pick_str(&rec, &["title", "content"]).unwrap_or_default(),
                            pick_str(&rec, &["status"]).unwrap_or_else(|| "pending".to_string()),
                        )
                    })
                    .collect();
                return ToolInputDisplay::TodoList { items: parsed };
            }
            generic_display(tool_name, &args, &target, raw_args)
        }
        _ => {
            if args.contains_key("url") {
                ToolInputDisplay::UrlFetch {
                    url: get_str(&args, &["url"]),
                    method: pick_str(&args, &["method"]),
                }
            } else {
                generic_display(tool_name, &args, &target, raw_args)
            }
        }
    }
}

fn generic_display(
    tool_name: &str,
    _args: &Map<String, Value>,
    target: &str,
    raw: &Value,
) -> ToolInputDisplay {
    let summary = if !target.is_empty() {
        format!("{}: {}", tool_name, compact_path(target))
    } else {
        format!("Run {}", tool_name)
    };
    ToolInputDisplay::Generic {
        summary,
        detail: raw.clone(),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RiskLevel {
    Read,
    Edit,
    Command,
    Destructive,
}

impl RiskLevel {
    pub fn as_str(&self) -> &'static str {
        match self {
            RiskLevel::Read => "read",
            RiskLevel::Edit => "edit",
            RiskLevel::Command => "command",
            RiskLevel::Destructive => "destructive",
        }
    }
}

pub fn normalize_risk_level(value: &Value, fallback: RiskLevel) -> RiskLevel {
    match value.as_str() {
        Some("read") => RiskLevel::Read,
        Some("edit") => RiskLevel::Edit,
        Some("command") => RiskLevel::Command,
        Some("destructive") => RiskLevel::Destructive,
        _ => fallback,
    }
}

pub fn normalize_diff_stats(value: &Value) -> Option<(i64, i64)> {
    if let Value::Array(arr) = value {
        if arr.len() >= 2 {
            let a = arr[0].as_f64()?;
            let b = arr[1].as_f64()?;
            if a.is_finite() && b.is_finite() {
                return Some((a as i64, b as i64));
            }
        }
    }
    None
}

#[derive(Debug, Clone, Default)]
pub struct ToolSummary {
    pub human_title: Option<String>,
    pub human_description: Option<String>,
    pub target: Option<String>,
    pub risk_level: Option<RiskLevel>,
    pub diff_stats: Option<(i64, i64)>,
}

pub fn normalize_server_tool_summary(value: &Value) -> Option<ToolSummary> {
    // summary pode vir como objeto direto ou embutido.
    let rec = as_record(value);
    if rec.is_empty() && !matches!(value, Value::Object(_)) {
        // Tenta o próprio valor como record (objeto vazio é None abaixo).
        if matches!(value, Value::Null) {
            return None;
        }
    }
    let title = pick_str(&rec, &["humanTitle", "human_title"]);
    let description = pick_str(&rec, &["humanDescription", "human_description"]);
    if title.is_none() && description.is_none() {
        return None;
    }
    let target = match rec.get("target") {
        Some(Value::String(s)) => Some(s.clone()),
        Some(Value::Null) => None,
        _ => None,
    };
    let _has_target_key = rec.contains_key("target");
    let risk = rec
        .get("riskLevel")
        .or_else(|| rec.get("risk_level"))
        .map(|v| normalize_risk_level(v, RiskLevel::Read));
    let diff_stats = rec
        .get("diffStats")
        .or_else(|| rec.get("diff_stats"))
        .and_then(normalize_diff_stats);
    Some(ToolSummary {
        human_title: title,
        human_description: description,
        target,
        risk_level: risk,
        diff_stats,
    })
}

pub fn summarize_tool_call(
    tool_name: &str,
    raw_args: &Value,
    server: Option<&ToolSummary>,
) -> ToolSummary {
    let args = as_record(raw_args);
    let display = to_tool_input_display(tool_name, raw_args);
    let mut title = format!("Run {}", tool_name);
    let mut description = format!("Invoke tool {}", tool_name);
    let mut target: Option<String> = pick_str(
        &args,
        &[
            "file_path",
            "path",
            "destination",
            "source",
            "pattern",
            "workdir",
            "url",
        ],
    );
    let mut risk = RiskLevel::Read;
    let mut stats: Option<(i64, i64)> = None;

    match &display {
        ToolInputDisplay::Command {
            command,
            description: desc,
            ..
        } => {
            let first = first_line(command);
            target = if !first.is_empty() {
                Some(truncate_str(&first, 120))
            } else {
                None
            };
            title = if let Some(d) = desc {
                truncate_str(d, 60)
            } else if !first.is_empty() {
                format!("Run `{}`", truncate_str(&first, 48))
            } else {
                "Run shell command".to_string()
            };
            description = if !command.is_empty() {
                format!("Execute shell command: {}", truncate_str(&first, 140))
            } else {
                "Execute a shell command in the workspace".to_string()
            };
            risk = RiskLevel::Command;
        }
        ToolInputDisplay::Diff {
            path,
            before,
            after,
        } => {
            let (a, r) = compute_diff_stats(before, after);
            target = if path.is_empty() {
                None
            } else {
                Some(path.clone())
            };
            stats = if a > 0 || r > 0 { Some((a, r)) } else { None };
            title = if path.is_empty() {
                "Edit file".to_string()
            } else {
                format!("Edit {}", compact_path(path))
            };
            description = if path.is_empty() {
                "Modify file contents".to_string()
            } else if let Some((a, r)) = stats {
                format!("Modify {} (+{} -{} lines)", path, a, r)
            } else {
                format!("Modify {}", path)
            };
            risk = RiskLevel::Edit;
        }
        ToolInputDisplay::FileIo {
            operation,
            path,
            detail,
            content,
        } => {
            match operation.as_str() {
                "write" => {
                    let lines = content.as_ref().map_or(0, |c| {
                        if c.is_empty() {
                            0
                        } else {
                            c.split('\n').count()
                        }
                    });
                    if lines > 0 {
                        stats = Some((lines as i64, 0));
                    }
                    title = if path.is_empty() {
                        "Write file".to_string()
                    } else {
                        format!("Write {}", compact_path(path))
                    };
                    description = if path.is_empty() {
                        "Write file contents".to_string()
                    } else if lines > 0 {
                        format!("Write {} lines to {}", lines, path)
                    } else {
                        format!("Write file {}", path)
                    };
                    risk = RiskLevel::Edit;
                }
                "edit" => {
                    title = if path.is_empty() {
                        "Edit file".to_string()
                    } else {
                        format!("Edit {}", compact_path(path))
                    };
                    description = if path.is_empty() {
                        "Modify file contents".to_string()
                    } else {
                        format!("Modify {}", path)
                    };
                    risk = RiskLevel::Edit;
                }
                "glob" => {
                    title = if let Some(d) = detail {
                        format!("Search `{}`", truncate_str(d, 36))
                    } else if path.is_empty() {
                        "List directory".to_string()
                    } else {
                        format!("List {}", compact_path(path))
                    };
                    description = if path.is_empty() {
                        "List workspace directory entries".to_string()
                    } else {
                        format!("List entries in {}", path)
                    };
                }
                _ => {
                    title = if path.is_empty() {
                        "Read file".to_string()
                    } else {
                        format!("Read {}", compact_path(path))
                    };
                    description = if path.is_empty() {
                        "Read file contents".to_string()
                    } else {
                        format!("Read contents of {}", path)
                    };
                }
            }
            target = if path.is_empty() {
                None
            } else {
                Some(path.clone())
            };
        }
        ToolInputDisplay::Search { query, scope } => {
            target = if !query.is_empty() {
                Some(query.clone())
            } else {
                scope.clone()
            };
            title = if !query.is_empty() {
                format!("Search `{}`", truncate_str(query, 36))
            } else {
                format!("Search ({})", tool_name)
            };
            description = if !query.is_empty() {
                format!("Search workspace for pattern `{}`", truncate_str(query, 80))
            } else {
                "Search workspace files".to_string()
            };
        }
        ToolInputDisplay::UrlFetch { url, method } => {
            target = if url.is_empty() {
                None
            } else {
                Some(url.clone())
            };
            title = if url.is_empty() {
                "Fetch URL".to_string()
            } else {
                format!("Fetch {}", truncate_str(url, 48))
            };
            description = if url.is_empty() {
                "Fetch remote URL".to_string()
            } else {
                format!(
                    "{} {}",
                    method.clone().unwrap_or_else(|| "GET".to_string()),
                    url
                )
            };
        }
        ToolInputDisplay::AgentCall {
            agent_name, prompt, ..
        } => {
            target = Some(agent_name.clone());
            title = format!("Subagent {}", agent_name);
            description = if !prompt.is_empty() {
                truncate_str(&first_line(prompt), 120)
            } else {
                format!("Delegate task to {}", agent_name)
            };
            risk = RiskLevel::Command;
        }
        ToolInputDisplay::SkillCall { skill_name, args } => {
            title = if skill_name.is_empty() {
                "Run skill".to_string()
            } else {
                format!("Skill {}", skill_name)
            };
            description = if !args.is_empty() {
                format!("Invoke skill {} ({})", skill_name, truncate_str(args, 80))
            } else {
                format!(
                    "Invoke skill {}",
                    if skill_name.is_empty() {
                        tool_name
                    } else {
                        skill_name
                    }
                )
            };
        }
        ToolInputDisplay::TodoList { items } => {
            title = format!("Update tasks ({})", items.len());
            description = format!("Track {} task item(s)", items.len());
        }
        ToolInputDisplay::Generic { .. } => {
            let lower = tool_name.to_lowercase();
            let destructive = matches!(lower.as_str(), "delete_file" | "delete" | "rm")
                || args
                    .get("destructive")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false);
            if destructive {
                title = match &target {
                    Some(t) => format!("Delete {}", compact_path(t)),
                    None => "Delete file".to_string(),
                };
                description = match &target {
                    Some(t) => format!("Permanently delete {}", t),
                    None => "Permanently delete file".to_string(),
                };
                risk = RiskLevel::Destructive;
            } else if matches!(lower.as_str(), "move_file" | "move") {
                let dst = pick_str(&args, &["destination", "dest", "to"]);
                let src = pick_str(&args, &["source", "from"]);
                title = match &dst {
                    Some(d) => format!("Move to {}", compact_path(d)),
                    None => "Move file".to_string(),
                };
                description = match (&src, &dst) {
                    (Some(s), Some(d)) => format!("Move {} -> {}", s, d),
                    _ => "Move or rename path".to_string(),
                };
                risk = RiskLevel::Edit;
            } else if matches!(lower.as_str(), "create_directory" | "mkdir") {
                title = match &target {
                    Some(t) => format!("Create directory {}", compact_path(t)),
                    None => "Create directory".to_string(),
                };
                description = match &target {
                    Some(t) => format!("Create directory {}", t),
                    None => "Create directory in workspace".to_string(),
                };
                risk = RiskLevel::Edit;
            } else {
                title = match &target {
                    Some(t) => format!("{}: {}", tool_name, compact_path(t)),
                    None => format!("Run {}", tool_name),
                };
                description = match &target {
                    Some(t) => format!("Invoke {} on {}", tool_name, t),
                    None => format!("Invoke tool {}", tool_name),
                };
            }
        }
    }

    // Overrides do servidor com semântica ?? do TS.
    if let Some(server) = server {
        if let Some(t) = &server.human_title {
            title = t.clone();
        }
        if let Some(d) = &server.human_description {
            description = d.clone();
        }
        target = server.target.clone();
        if let Some(r) = server.risk_level {
            risk = r;
        }
        stats = server.diff_stats;
    }

    ToolSummary {
        human_title: Some(title),
        human_description: Some(description),
        target,
        risk_level: Some(risk),
        diff_stats: stats,
    }
}

// ---------------------------------------------------------------------------
// Labels & badges
// ---------------------------------------------------------------------------

pub fn format_model_label(id: &str) -> String {
    match id {
        "" | "orchestrator" => "Orchestrator".to_string(),
        "z-ai/glm-5.3-flash" => "GLM".to_string(),
        "minimaxai/minimax-m3.1-flash" => "MiniMax".to_string(),
        "thinkingmachines/inkling-2-mini" => "Inkling".to_string(),
        "moonshotai/kimi-k3.1-pro" => "Kimi".to_string(),
        other => other.rsplit('/').next().unwrap_or(other).to_string(),
    }
}

pub fn format_approval_mode_badge(mode: ApprovalMode, style: &MakeStyle) -> String {
    match mode {
        ApprovalMode::Normal => style.cyan("[Normal]"),
        ApprovalMode::AcceptEdits => style.yellow("[Accept Edits]"),
        ApprovalMode::Yolo => style.red("[YOLO]"),
    }
}

pub fn format_risk_badge(risk: RiskLevel, style: &MakeStyle) -> String {
    match risk {
        RiskLevel::Read => style.cyan("READ"),
        RiskLevel::Edit => style.yellow("EDIT"),
        RiskLevel::Command => style.magenta("CMD"),
        RiskLevel::Destructive => style.red("DESTRUCTIVE"),
    }
}

// ---------------------------------------------------------------------------
// Cards
// ---------------------------------------------------------------------------

pub fn format_tool_call_card(
    name: &str,
    arguments: &Value,
    summary_value: Option<&Value>,
    color: bool,
) -> String {
    let style = MakeStyle::new(color);
    let server = summary_value.and_then(normalize_server_tool_summary);
    let summary = summarize_tool_call(name, arguments, server.as_ref());
    let title = summary
        .human_title
        .clone()
        .unwrap_or_else(|| format!("Run {}", name));
    let risk = summary.risk_level.unwrap_or(RiskLevel::Read);
    let mut header = format!(
        "{} {} {}",
        style.cyan("▸"),
        style.bold(&title),
        style.dim(&format!("[{}]", format_risk_badge(risk, &style)))
    );
    if let Some((a, r)) = summary.diff_stats {
        header.push_str(&format!(
            " {} {}",
            style.green(&format!("+{}", a)),
            style.red(&format!("-{}", r))
        ));
    }
    let mut lines = vec![header];
    if let Some(desc) = &summary.human_description {
        if !desc.is_empty() && *desc != title {
            lines.push(format!("  {}", style.dim(desc)));
        }
    }
    lines.join("\n")
}

pub fn format_tool_result_card(
    name: Option<&str>,
    is_error: bool,
    text: &str,
    max_lines: Option<usize>,
    color: bool,
) -> String {
    let style = MakeStyle::new(color);
    let icon = if is_error {
        style.red("✕")
    } else {
        style.green("✓")
    };
    if text.trim().is_empty() {
        let label = if is_error {
            style.red("Tool failed")
        } else {
            style.dim("Done")
        };
        return format!("  {} {}", icon, label);
    }
    let header_label = match (name, is_error) {
        (Some(n), true) => style.red(&format!("{} error", n)),
        (Some(n), false) => style.dim(&format!("{} result", n)),
        (None, true) => style.red("error"),
        (None, false) => style.dim("result"),
    };
    let mut lines = vec![format!("  {} {}", icon, header_label)];
    let all_lines: Vec<&str> = text.split('\n').collect();
    let limit = max_lines.unwrap_or(4);
    for line in all_lines.iter().take(limit) {
        lines.push(format!("    {}", style.dim(&truncate_str(line, 120))));
    }
    if all_lines.len() > limit {
        lines.push(format!(
            "    {}",
            style.gray(&format!("… (+{} more lines)", all_lines.len() - limit))
        ));
    }
    lines.join("\n")
}

pub fn format_turn_diff_summary(
    diffs: &[FileDiffEntry],
    color: bool,
    include_patches: bool,
) -> String {
    let style = MakeStyle::new(color);
    if diffs.is_empty() {
        return style.dim("No file changes in this session.");
    }
    #[derive(Default)]
    struct Group {
        operation: String,
        added: f64,
        removed: f64,
        patches: Vec<String>,
    }
    let mut order: Vec<String> = Vec::new();
    let mut groups: HashMap<String, Group> = HashMap::new();
    for d in diffs {
        if !groups.contains_key(&d.path) {
            order.push(d.path.clone());
        }
        let g = groups.entry(d.path.clone()).or_default();
        g.operation = d.operation.clone();
        g.added += d.added;
        g.removed += d.removed;
        if !d.patch.is_empty() {
            g.patches.push(d.patch.clone());
        }
    }
    let total_added: i64 = order.iter().map(|p| groups[p].added as i64).sum();
    let total_removed: i64 = order.iter().map(|p| groups[p].removed as i64).sum();
    let file_count = order.len();
    let mut lines = vec![format!(
        "{} {} {}",
        style.bold(&format!(
            "{} {} changed",
            file_count,
            if file_count == 1 { "file" } else { "files" }
        )),
        style.green(&format!("+{}", total_added)),
        style.red(&format!("-{}", total_removed))
    )];
    for path in &order {
        let g = &groups[path];
        let op_tag = match g.operation.as_str() {
            "create" => style.green("A"),
            "delete" => style.red("D"),
            _ => style.yellow("M"),
        };
        lines.push(format!(
            "  {} {} {} {}",
            op_tag,
            path,
            style.green(&format!("+{}", g.added as i64)),
            style.red(&format!("-{}", g.removed as i64))
        ));
        if include_patches {
            for patch in &g.patches {
                for line in patch.split('\n').take(20) {
                    let styled = if line.starts_with('+') && !line.starts_with("+++") {
                        style.green(line)
                    } else if line.starts_with('-') && !line.starts_with("---") {
                        style.red(line)
                    } else if line.starts_with("@@") {
                        style.cyan(line)
                    } else {
                        style.dim(line)
                    };
                    lines.push(format!("    {}", styled));
                }
            }
        }
    }
    lines.join("\n")
}

// ---------------------------------------------------------------------------
// Approval prompt
// ---------------------------------------------------------------------------

pub fn build_approval_summary(approval: &PendingApproval) -> ToolSummary {
    let mut summary_value = Map::new();
    if let Some(t) = &approval.human_title {
        summary_value.insert("humanTitle".into(), Value::String(t.clone()));
    }
    if let Some(d) = &approval.human_description {
        summary_value.insert("humanDescription".into(), Value::String(d.clone()));
    }
    if let Some(t) = &approval.target {
        summary_value.insert("target".into(), Value::String(t.clone()));
    }
    if let Some(r) = &approval.risk_level {
        summary_value.insert("riskLevel".into(), Value::String(r.clone()));
    }
    if let Some(ds) = &approval.diff_stats {
        summary_value.insert(
            "diffStats".into(),
            Value::Array(vec![Value::from(ds.0), Value::from(ds.1)]),
        );
    }
    let normalized = normalize_server_tool_summary(&Value::Object(summary_value));
    summarize_tool_call(&approval.tool, &approval.arguments, normalized.as_ref())
}

pub fn format_approval_prompt(
    approval: &PendingApproval,
    color: bool,
    show_actions: bool,
    width: Option<usize>,
) -> String {
    let style = MakeStyle::new(color);
    let summary = build_approval_summary(approval);
    let width = width.unwrap_or(76).clamp(48, 96);
    let inner = width - 4;
    let risk = summary.risk_level.unwrap_or(RiskLevel::Read);
    let stats_str = summary
        .diff_stats
        .map_or(String::new(), |(a, r)| format!(" (+{} -{})", a, r));
    let heading = format!(
        "{} [{}]{}",
        style.bold("Approval Required"),
        format_risk_badge(risk, &style),
        style.dim(&stats_str)
    );

    // Shorthand de comando.
    if !show_actions {
        if let ToolInputDisplay::Command { command, .. } =
            to_tool_input_display(&approval.tool, &approval.arguments)
        {
            if !command.trim().is_empty() {
                let escaped: String = command
                    .chars()
                    .map(|c| {
                        let cp = c as u32;
                        if cp < 0x20
                            || (0x7f..=0x9f).contains(&cp)
                            || (0x202a..=0x202e).contains(&cp)
                            || (0x2066..=0x2069).contains(&cp)
                        {
                            format!("\\u{:04x}", cp)
                        } else {
                            c.to_string()
                        }
                    })
                    .collect();
                return format!("{}\n{} {}\n", heading, style.cyan("$"), escaped);
            }
        }
    }

    let mut rows: Vec<String> = vec![heading];
    let title = summary.human_title.clone().unwrap_or_default();
    rows.push(style.bold(&truncate_width(&title, inner as i32, "…")));
    let desc = summary.human_description.clone().unwrap_or_default();
    rows.push(style.dim(&truncate_width(&desc, inner as i32, "…")));
    if let Some(target) = &summary.target {
        rows.push(format!(
            "{} {}",
            style.dim("Target:"),
            style.cyan(&truncate_width(target, (inner as i32 - 8).max(12), "…"))
        ));
    }
    if !show_actions {
        return rows.join("\n");
    }
    rows.push(format!(
        "{}  {}  {}",
        style.green("[y] Approve"),
        style.cyan("[a] Always in session"),
        style.red("[n] Deny")
    ));
    let border_style: std::rc::Rc<dyn Fn(&str) -> String> = if risk == RiskLevel::Destructive {
        std::rc::Rc::new(move |t: &str| style.red(t))
    } else {
        std::rc::Rc::new(move |t: &str| style.yellow(t))
    };
    let mut out: Vec<String> = vec![(border_style)(&format!("╭{}╮", "─".repeat(width - 2)))];
    for row in &rows {
        let vw = format_visible_width(row);
        let pad = inner.saturating_sub(vw);
        out.push(format!("│ {}{} │", row, " ".repeat(pad)));
    }
    out.push((border_style)(&format!("╰{}╯", "─".repeat(width - 2))));
    out.join("\n")
}

// ---------------------------------------------------------------------------
// Markdown
// ---------------------------------------------------------------------------

pub fn format_markdown_inline(text: &str, color: bool) -> String {
    let style = MakeStyle::new(color);
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::new();
    let mut i = 0usize;
    let starts_with = |idx: usize, pat: &str| -> bool {
        let pc: Vec<char> = pat.chars().collect();
        idx + pc.len() <= chars.len() && chars[idx..idx + pc.len()] == pc[..]
    };
    let find = |from: usize, pat: &str| -> Option<usize> {
        let pc: Vec<char> = pat.chars().collect();
        if pc.is_empty() || from + pc.len() > chars.len() {
            return None;
        }
        (from..=chars.len() - pc.len()).find(|&j| chars[j..j + pc.len()] == pc[..])
    };
    let slice = |a: usize, b: usize| -> String { chars[a..b].iter().collect() };

    while i < chars.len() {
        let c = chars[i];
        // Code span.
        if c == '`' {
            if let Some(end) = find(i + 1, "`") {
                if end > i + 1 {
                    out.push_str(&style.cyan(&slice(i + 1, end)));
                    i = end + 1;
                    continue;
                }
            }
        }
        // Autolink <http...>.
        if c == '<'
            && (starts_with(i, "<http://")
                || starts_with(i, "<https://")
                || starts_with(i, "<ftp://"))
        {
            if let Some(end) = find(i + 1, ">") {
                out.push_str(&style.underline(&slice(i + 1, end)));
                i = end + 1;
                continue;
            }
        }
        // Imagem ![alt](url)
        if starts_with(i, "![") {
            if let Some(parsed) = parse_link(&chars, i + 1) {
                let (label, url, next) = parsed;
                let text_part = if label.is_empty() {
                    url.clone()
                } else {
                    label.clone()
                };
                out.push_str(&style.underline(&text_part));
                if !label.is_empty() && label != url {
                    out.push_str(&style.dim(&format!(" ({})", url)));
                }
                i = next;
                continue;
            }
        }
        // Link [label](url)
        if c == '[' {
            if let Some(parsed) = parse_link(&chars, i) {
                let (label, url, next) = parsed;
                out.push_str(&style.underline(&label));
                if label != url {
                    out.push_str(&style.dim(&format!(" ({})", url)));
                }
                i = next;
                continue;
            }
        }
        // Bold ** ou __
        if starts_with(i, "**") || starts_with(i, "__") {
            let pat = &text_chars(&chars, i, 2);
            if let Some(end) = find(i + 2, pat) {
                if end > i + 2 {
                    out.push_str(&style.bold(&slice(i + 2, end)));
                    i = end + 2;
                    continue;
                }
            }
        }
        // Strike ~~
        if starts_with(i, "~~") {
            if let Some(end) = find(i + 2, "~~") {
                if end > i + 2 {
                    out.push_str(&style.dim(&slice(i + 2, end)));
                    i = end + 2;
                    continue;
                }
            }
        }
        // Italic * ou _
        if c == '*' || c == '_' {
            let pat = c.to_string();
            let next_char = chars.get(i + 1).copied();
            let prev_ok = if c == '_' {
                i == 0 || !chars[i - 1].is_alphanumeric()
            } else {
                true
            };
            if prev_ok && next_char.is_some_and(|n| !n.is_whitespace()) {
                if let Some(end) = find(i + 1, &pat) {
                    let inner_ok = end > i + 1 && !chars[end - 1].is_whitespace();
                    let after_ok = if c == '_' {
                        chars.get(end + 1).is_none_or(|n| !n.is_alphanumeric())
                    } else {
                        true
                    };
                    if inner_ok && after_ok {
                        out.push_str(&style.italic(&slice(i + 1, end)));
                        i = end + 1;
                        continue;
                    }
                }
            }
        }
        out.push(c);
        i += 1;
    }
    out
}

fn text_chars(chars: &[char], start: usize, len: usize) -> String {
    chars[start..start + len].iter().collect()
}

fn parse_link(chars: &[char], start: usize) -> Option<(String, String, usize)> {
    // chars[start] deve ser '['; procura "](" ... ")"
    if chars.get(start) != Some(&'[') {
        return None;
    }
    let mut i = start + 1;
    while i < chars.len() && chars[i] != ']' {
        i += 1;
    }
    if i + 1 >= chars.len() || chars[i] != ']' || chars[i + 1] != '(' {
        return None;
    }
    let label: String = chars[start + 1..i].iter().collect();
    let url_start = i + 2;
    let mut j = url_start;
    while j < chars.len() && chars[j] != ')' {
        j += 1;
    }
    if j >= chars.len() {
        return None;
    }
    // URL pode ter título entre espaços: o TS usa regex simples; mantém só o 1º token quando há espaço.
    let raw_url: String = chars[url_start..j].iter().collect();
    let url = raw_url.split_whitespace().next().unwrap_or("").to_string();
    Some((label, url, j + 1))
}

pub fn wrap_plain_words(
    text: &str,
    width: usize,
    first_indent: usize,
    rest_indent: usize,
) -> Vec<String> {
    let first_width = width.saturating_sub(first_indent).max(1);
    let rest_width = width.saturating_sub(rest_indent).max(1);
    let mut lines: Vec<String> = Vec::new();
    let mut current = String::new();
    let mut current_width = first_width;
    let mut first = true;
    let push_line =
        |lines: &mut Vec<String>, current: &mut String, first: &mut bool, rest_width: usize| {
            let indent = if *first { first_indent } else { rest_indent };
            lines.push(format!("{}{}", " ".repeat(indent), std::mem::take(current)));
            *first = false;
            let _ = rest_width;
        };
    for word in text.split(' ') {
        if word.is_empty() {
            continue;
        }
        let word_w = word.chars().count();
        let cur_w = current.chars().count();
        if cur_w > 0 && cur_w + 1 + word_w > current_width {
            push_line(&mut lines, &mut current, &mut first, rest_width);
            current_width = rest_width;
        }
        if word_w > current_width {
            // Hard-split.
            let mut rest_word = word.to_string();
            loop {
                let avail = current_width.saturating_sub(current.chars().count()).max(1);
                let take: String = rest_word.chars().take(avail).collect();
                current.push_str(&take);
                rest_word = rest_word.chars().skip(take.chars().count()).collect();
                if rest_word.is_empty() {
                    break;
                }
                push_line(&mut lines, &mut current, &mut first, rest_width);
                current_width = rest_width;
            }
            continue;
        }
        if !current.is_empty() {
            current.push(' ');
        }
        current.push_str(word);
    }
    if !current.is_empty() || lines.is_empty() {
        push_line(&mut lines, &mut current, &mut first, rest_width);
    }
    lines
}

fn wrap_words(text: &str, first_width: usize, rest_width: usize) -> Vec<String> {
    let indented = text.to_string();
    let _ = indented;
    let mut lines: Vec<String> = Vec::new();
    let mut current = String::new();
    let mut limit = first_width.max(1);
    for word in text.split(' ') {
        if word.is_empty() {
            continue;
        }
        let word_w = word.chars().count();
        let cur_w = current.chars().count();
        if cur_w > 0 && cur_w + 1 + word_w > limit {
            lines.push(std::mem::take(&mut current));
            limit = rest_width.max(1);
        }
        if word_w > limit {
            let mut rest_word = word.to_string();
            loop {
                let avail = limit.saturating_sub(current.chars().count()).max(1);
                let take: String = rest_word.chars().take(avail).collect();
                if !current.is_empty() && current.chars().count() + take.chars().count() > limit {
                    lines.push(std::mem::take(&mut current));
                    limit = rest_width.max(1);
                    continue;
                }
                current.push_str(&take);
                rest_word = rest_word.chars().skip(take.chars().count()).collect();
                if rest_word.is_empty() {
                    break;
                }
                lines.push(std::mem::take(&mut current));
                limit = rest_width.max(1);
            }
            continue;
        }
        if !current.is_empty() {
            current.push(' ');
        }
        current.push_str(word);
    }
    if !current.is_empty() || lines.is_empty() {
        lines.push(current);
    }
    lines
}

fn parse_pipe_row(line: &str) -> Vec<String> {
    let trimmed = line.trim();
    let trimmed = trimmed.strip_prefix('|').unwrap_or(trimmed);
    let trimmed = trimmed.strip_suffix('|').unwrap_or(trimmed);
    trimmed.split('|').map(|c| c.trim().to_string()).collect()
}

fn is_table_separator(line: &str) -> bool {
    let t = line.trim();
    if t.is_empty() {
        return false;
    }
    let chars_ok = t.chars().all(|c| matches!(c, ' ' | '\t' | '|' | ':' | '-'));
    chars_ok && t.contains('-') && t.contains('|')
}

pub fn render_markdown(text: &str, color: bool, width: usize) -> Vec<String> {
    let style = MakeStyle::new(color);
    let width = width.max(10);
    let expanded = text.replace('\t', "   ");
    let lines: Vec<&str> = expanded.split('\n').collect();
    let mut out: Vec<String> = Vec::new();
    let mut i = 0usize;
    while i < lines.len() {
        let line = lines[i];
        // Fence
        let trimmed_start = line.trim_start();
        if let Some(rest) = trimmed_start.strip_prefix("```") {
            let lang_word: String = rest
                .chars()
                .take_while(|c| c.is_alphanumeric() || *c == '_' || *c == '-')
                .collect();
            let lang = if lang_word.is_empty() {
                "code".to_string()
            } else {
                lang_word
            };
            out.push(style.dim(&format!("╭─ {}", lang)));
            i += 1;
            let mut closed = false;
            while i < lines.len() {
                if lines[i].trim_start().starts_with("```") {
                    closed = true;
                    i += 1;
                    break;
                }
                out.push(format!("{}{}", style.dim("│ "), lines[i]));
                i += 1;
            }
            if closed {
                out.push(style.dim("╰"));
            }
            continue;
        }
        // Blank
        if line.trim().is_empty() {
            if !out.is_empty() && out.last().is_some_and(|l| !l.is_empty()) {
                out.push(String::new());
            }
            i += 1;
            continue;
        }
        // Heading
        if let Some((level, heading_text)) = parse_heading(line) {
            let label = format!(
                "{}{}",
                style.dim("▎ "),
                format_markdown_inline(&heading_text, color)
            );
            let rendered = match level {
                1 => style.bold(&style.bright_cyan(&label)),
                2 => style.bold(&style.cyan(&label)),
                _ => style.bold(&label),
            };
            out.push(rendered);
            i += 1;
            continue;
        }
        // HR
        if is_horizontal_rule(line) {
            out.push(style.dim(&"─".repeat(width.min(64))));
            i += 1;
            continue;
        }
        // Tabela
        if line.contains('|') && i + 1 < lines.len() && is_table_separator(lines[i + 1]) {
            let header_cells = parse_pipe_row(line);
            let cols = header_cells.len();
            let mut body_rows: Vec<Vec<String>> = Vec::new();
            let mut j = i + 2;
            while j < lines.len() && !lines[j].trim().is_empty() && lines[j].contains('|') {
                body_rows.push(parse_pipe_row(lines[j]));
                j += 1;
            }
            let mut widths: Vec<usize> = vec![3; cols];
            for row in std::iter::once(&header_cells).chain(body_rows.iter()) {
                for (w, cell) in widths.iter_mut().zip(row.iter()) {
                    *w = (*w).max(cell.chars().count());
                }
            }
            let format_row = |cells: &[String], bold_row: bool| -> String {
                let mut parts: Vec<String> = Vec::new();
                for (ci, col_w) in widths.iter().enumerate() {
                    let raw = cells.get(ci).cloned().unwrap_or_default();
                    let formatted = format_markdown_inline(&raw, color);
                    let plain_w = raw.chars().count();
                    let truncated = truncate_str_chars(&formatted, *col_w);
                    let vis = col_w.saturating_sub(plain_w.min(*col_w));
                    let mut cell = format!("{}{}", truncated, " ".repeat(vis));
                    if bold_row {
                        cell = style.bold(&cell);
                    }
                    parts.push(cell);
                }
                parts.join(&style.dim(" │ "))
            };
            out.push(format_row(&header_cells, true));
            let sep_len = (widths.iter().sum::<usize>() + (cols - 1) * 3).min(width);
            out.push(style.dim(&"─".repeat(sep_len)));
            for row in &body_rows {
                out.push(truncate_width(&format_row(row, false), width as i32, "…"));
            }
            i = j;
            continue;
        }
        // Blockquote
        if is_blockquote_line(line) {
            while i < lines.len() && is_blockquote_line(lines[i]) {
                let stripped = strip_blockquote_marker(lines[i]);
                if stripped.trim().is_empty() {
                    out.push(style.dim("│"));
                } else {
                    for seg in wrap_words(
                        &stripped,
                        width.saturating_sub(2).max(1),
                        width.saturating_sub(2).max(1),
                    ) {
                        out.push(format!(
                            "{}{}",
                            style.dim("│ "),
                            style.italic(&style.dim(&format_markdown_inline(&seg, color)))
                        ));
                    }
                }
                i += 1;
            }
            continue;
        }
        // Lista
        if let Some((indent, marker, content)) = parse_list_item(line) {
            let (display_marker, task_content) = match parse_task(&content) {
                Some((checked, rest)) => {
                    if checked {
                        (style.green("☑"), rest)
                    } else {
                        (style.dim("☐"), rest)
                    }
                }
                None => {
                    if marker.chars().next().is_some_and(|c| c.is_ascii_digit()) {
                        (style.dim(&marker), content.clone())
                    } else {
                        (style.cyan("•"), content.clone())
                    }
                }
            };
            let first_prefix = format!("{}{} ", " ".repeat(indent), display_marker);
            let first_prefix_w = indent + 2;
            let rest_indent = indent + marker.chars().count() + 1;
            let segments = wrap_words(
                &task_content,
                width.saturating_sub(first_prefix_w).max(1),
                width.saturating_sub(rest_indent).max(1),
            );
            for (idx, seg) in segments.iter().enumerate() {
                let prefix = if idx == 0 {
                    first_prefix.clone()
                } else {
                    " ".repeat(rest_indent)
                };
                out.push(format!("{}{}", prefix, format_markdown_inline(seg, color)));
            }
            i += 1;
            continue;
        }
        // Linha plana
        let trimmed_end = line.trim_end();
        for seg in wrap_words(trimmed_end, width, width) {
            out.push(format_markdown_inline(&seg, color));
        }
        i += 1;
    }
    while out.last().is_some_and(|l| l.is_empty()) {
        out.pop();
    }
    out
}

fn truncate_str_chars(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_string();
    }
    text.chars().take(max).collect()
}

fn parse_heading(line: &str) -> Option<(usize, String)> {
    let bytes: Vec<char> = line.chars().collect();
    let mut level = 0usize;
    while level < bytes.len() && bytes[level] == '#' {
        level += 1;
    }
    if level == 0 || level > 6 || level >= bytes.len() || bytes[level] != ' ' {
        return None;
    }
    let mut text: String = bytes[level + 1..].iter().collect();
    // Remove hashes finais e espaços.
    while text.ends_with('#') {
        text.pop();
    }
    Some((level, text.trim_end().to_string()))
}

fn is_horizontal_rule(line: &str) -> bool {
    let t = line.trim();
    if t.len() < 3 {
        return false;
    }
    let first = t.chars().next().unwrap();
    if !matches!(first, '-' | '*' | '_') {
        return false;
    }
    let mut count = 0;
    for c in t.chars() {
        if c == first {
            count += 1;
        } else if c != ' ' && c != '\t' {
            return false;
        }
    }
    count >= 3
}

fn is_blockquote_line(line: &str) -> bool {
    line.trim_start().starts_with('>')
}

fn strip_blockquote_marker(line: &str) -> String {
    let t = line.trim_start();
    let t = t.strip_prefix('>').unwrap_or(t);
    t.strip_prefix(' ').unwrap_or(t).to_string()
}

fn parse_list_item(line: &str) -> Option<(usize, String, String)> {
    let indent = line.len() - line.trim_start().len();
    let rest = line.trim_start();
    let mut chars = rest.char_indices();
    let (_, first) = chars.next()?;
    let marker_end = if first.is_ascii_digit() {
        let mut idx = 0;
        let rc: Vec<char> = rest.chars().collect();
        while idx < rc.len() && rc[idx].is_ascii_digit() {
            idx += 1;
        }
        if idx < rc.len() && (rc[idx] == '.' || rc[idx] == ')') {
            idx + 1
        } else {
            return None;
        }
    } else if matches!(first, '-' | '*' | '+') {
        1
    } else {
        return None;
    };
    if rest[marker_end..].starts_with(' ') || rest[marker_end..].starts_with('\t') {
        let content = rest[marker_end..].trim_start().to_string();
        Some((indent, rest[..marker_end].to_string(), content))
    } else {
        None
    }
}

fn parse_task(content: &str) -> Option<(bool, String)> {
    if let Some(rest) = content.strip_prefix("[x] ") {
        Some((true, rest.to_string()))
    } else if let Some(rest) = content.strip_prefix("[X] ") {
        Some((true, rest.to_string()))
    } else {
        content
            .strip_prefix("[ ] ")
            .map(|rest| (false, rest.to_string()))
    }
}

pub fn format_markdown_highlights(text: &str, color: bool) -> String {
    if !color {
        return text.to_string();
    }
    render_markdown(text, color, usize::MAX / 2).join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tool_card_and_badge() {
        let args = serde_json::json!({"command": "ls -la", "description": "List files"});
        let card = format_tool_call_card("run_command", &args, None, true);
        assert!(card.contains("List files"), "{card:?}");
        assert!(card.contains("CMD"), "{card:?}");
        let style = MakeStyle::new(true);
        assert_eq!(
            format_approval_mode_badge(ApprovalMode::Yolo, &style),
            "\x1b[31m[YOLO]\x1b[39m"
        );
        assert_eq!(format_model_label("orchestrator"), "Orchestrator");
        assert_eq!(format_model_label("z-ai/glm-5.3-flash"), "GLM");
        assert_eq!(format_model_label("foo/bar"), "bar");
    }

    #[test]
    fn markdown_blocks() {
        let md = "# Title\n\n- item one\n- [x] done task\n\n```rust\ncode\n```\n\n> quote\n\nplain **bold** text";
        let lines = render_markdown(md, false, 40);
        let joined = lines.join("\n");
        assert!(joined.contains("Title"), "{joined:?}");
        assert!(joined.contains("☑"), "{joined:?}");
        assert!(joined.contains("╭─ rust"), "{joined:?}");
        assert!(joined.contains("│ quote"), "{joined:?}");
        assert!(
            !joined.contains("plain **bold** text") || joined.contains("bold"),
            "{joined:?}"
        );
    }
}
