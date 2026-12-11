//! Port de `pi-tui/autocomplete.ts`: provider combinado de slash commands,
//! skills (`$`), menções `@arquivo` (fd ou listagem síncrona) e paths.

use crate::pi_tui::fuzzy::fuzzy_filter;
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::rc::Rc;

#[derive(Debug, Clone, Default)]
pub struct AutocompleteItem {
    pub value: String,
    pub label: String,
    pub description: Option<String>,
    pub data: Value,
}

#[derive(Debug, Clone, Default)]
pub struct AutocompleteSuggestions {
    pub items: Vec<AutocompleteItem>,
    pub prefix: String,
}

#[derive(Debug, Clone)]
pub struct AutocompleteContext {
    pub lines: Vec<String>,
    pub cursor_line: usize,
    pub cursor_col: usize, // byte na linha
}

#[derive(Debug, Clone)]
pub struct AutocompletePreviewContext {
    pub lines: Vec<String>,
    pub cursor_line: usize,
    pub cursor_col: usize,
    pub previous: AutocompleteContext,
    pub previous_suggestions: AutocompleteSuggestions,
}

pub trait AutocompleteProvider {
    fn trigger_characters(&self) -> Vec<char> {
        vec!['@', '#']
    }
    fn autocomplete_debounce_ms(&self) -> u64 {
        20
    }
    fn get_autocomplete_preview(
        &self,
        _ctx: &AutocompletePreviewContext,
    ) -> Option<AutocompleteSuggestions> {
        None
    }
    fn get_suggestions(
        &mut self,
        ctx: &AutocompleteContext,
        force: bool,
    ) -> Option<AutocompleteSuggestions>;
    fn apply_completion(
        &self,
        ctx: &AutocompleteContext,
        item: &AutocompleteItem,
        prefix: &str,
    ) -> (Vec<String>, usize, usize);
    fn should_trigger_file_completion(&self, ctx: &AutocompleteContext) -> bool {
        default_should_trigger_file_completion(ctx)
    }
}

pub fn default_should_trigger_file_completion(ctx: &AutocompleteContext) -> bool {
    let line = ctx
        .lines
        .get(ctx.cursor_line)
        .map(|s| s.as_str())
        .unwrap_or("");
    let trimmed = line.trim_start();
    !(trimmed.starts_with('/') && !trimmed.contains(char::is_whitespace))
}

pub type ArgumentCompletionsFn = Rc<dyn Fn(&str) -> Option<Vec<AutocompleteItem>>>;

#[derive(Clone)]
pub struct SlashCommand {
    pub name: String,
    pub description: Option<String>,
    pub argument_hint: Option<String>,
    pub get_argument_completions: Option<ArgumentCompletionsFn>,
}

pub struct CombinedAutocompleteProvider {
    commands: Vec<SlashCommand>,
    base_path: PathBuf,
    fd_path: Option<PathBuf>,
    additional_base_paths: Vec<PathBuf>,
    include_gitignored_files: bool,
}

impl CombinedAutocompleteProvider {
    pub fn new(
        commands: Vec<SlashCommand>,
        base_path: PathBuf,
        fd_path: Option<PathBuf>,
        additional_base_paths: Vec<PathBuf>,
        include_gitignored_files: bool,
    ) -> Self {
        Self {
            commands,
            base_path,
            fd_path,
            additional_base_paths,
            include_gitignored_files,
        }
    }

    fn roots(&self) -> Vec<PathBuf> {
        let mut roots = vec![self.base_path.clone()];
        roots.extend(self.additional_base_paths.iter().cloned());
        roots
    }
}

fn line_before_cursor(ctx: &AutocompleteContext) -> String {
    match ctx.lines.get(ctx.cursor_line) {
        Some(line) => line[..ctx.cursor_col.min(line.len())].to_string(),
        None => String::new(),
    }
}

/// Token final (após o último espaço) com wrappers removidos para análise.
struct TokenInfo {
    token: String,
    quoted_at: bool,
    quoted_plain: bool,
}

fn token_info(before: &str) -> TokenInfo {
    let start = before
        .rfind(char::is_whitespace)
        .map(|i| i + 1)
        .unwrap_or(0);
    let token = &before[start..];
    let quoted_at =
        token.starts_with("@\"") || token.starts_with('"') && token[1..].starts_with('@');
    let quoted_at = quoted_at || token.starts_with("@\"");
    let inner_start = token.find('"');
    let quoted_plain = inner_start == Some(0);
    let _ = quoted_at;
    TokenInfo {
        token: token.to_string(),
        quoted_at: token.starts_with("@\"")
            || (token.starts_with('"') && token.len() > 1 && token[1..].starts_with('@')),
        quoted_plain,
    }
}

fn strip_wrappers(token: &str) -> &str {
    token.trim_start_matches(['(', '[', '{', '<', '`'])
}

fn score_file_match(path: &str, query: &str, is_dir: bool) -> i32 {
    let name = Path::new(path)
        .file_name()
        .map(|s| s.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    let q = query.to_lowercase();
    let p = path.to_lowercase();
    let mut score = if name == q {
        100
    } else if name.starts_with(&q) {
        80
    } else if name.contains(&q) {
        50
    } else if p.contains(&q) {
        30
    } else {
        0
    };
    if is_dir {
        score += 10;
    }
    score
}

fn is_dir_follow(path: &Path) -> bool {
    path.is_dir()
}

impl CombinedAutocompleteProvider {
    fn skill_suggestions(&self, before: &str) -> Option<AutocompleteSuggestions> {
        // (?:^|\s)(\$[a-z\d-]*)$ case-insensitive no fim de `before`.
        let bytes = before.as_bytes();
        let trimmed_end = before.trim_end();
        if !trimmed_end.starts_with('$') && !trimmed_end.contains(" $") {
            // procura último '$' após fronteira
        }
        let mut search_from = trimmed_end.len();
        loop {
            let slice = &trimmed_end[..search_from];
            let dollar = slice.rfind('$')?;
            let boundary_ok = dollar == 0
                || bytes
                    .get(dollar.wrapping_sub(1))
                    .is_some_and(|b| b.is_ascii_whitespace());
            let suffix = &trimmed_end[dollar..];
            let valid = suffix[1..]
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-');
            if boundary_ok && valid {
                let name_part = &suffix[1..];
                let items: Vec<AutocompleteItem> = self
                    .commands
                    .iter()
                    .filter(|c| c.name.starts_with("skill:"))
                    .filter(|c| {
                        let bare = &c.name["skill:".len()..];
                        fuzzy_filter(&[bare.to_string()], name_part, &|s: &String| s.clone()).len()
                            == 1
                            || bare.to_lowercase().starts_with(&name_part.to_lowercase())
                    })
                    .map(|c| {
                        let bare = &c.name["skill:".len()..];
                        AutocompleteItem {
                            value: format!("${}", bare),
                            label: format!("${}", bare),
                            description: c.description.clone(),
                            data: Value::Null,
                        }
                    })
                    .collect();
                return Some(AutocompleteSuggestions {
                    items,
                    prefix: suffix.to_string(),
                });
            }
            if dollar == 0 {
                return None;
            }
            let _ = bytes;
            search_from = dollar;
            if search_from == 0 {
                return None;
            }
        }
    }

    fn at_suggestions(&self, info: &TokenInfo) -> Option<AutocompleteSuggestions> {
        let token = strip_wrappers(&info.token);
        let (prefix_raw, quoted): (String, bool) = if info.quoted_at || token.starts_with("@\"") {
            let inner = token.trim_start_matches('@').trim_start_matches('"');
            let inner = inner.split('"').next().unwrap_or(inner);
            (format!("@{}", inner), true)
        } else {
            let at = token.find('@')?;
            let cand = &token[at..];
            // token deve começar com @ após wrappers
            if at != 0 {
                return None;
            }
            (cand.to_string(), false)
        };
        let query = prefix_raw[1..].to_string();
        // Recusa prefixos absolutos/~/.. crus.
        if query.starts_with('/')
            || query.starts_with('~')
            || query == ".."
            || query.starts_with("../")
        {
            return None;
        }
        let _ = quoted;
        let matches = self.search_files(&query);
        let items = matches
            .into_iter()
            .map(|(path, is_dir)| {
                let wrapped = if quoted {
                    format!("@\"{}\"", path)
                } else {
                    format!("@{}", path)
                };
                AutocompleteItem {
                    value: wrapped,
                    label: if is_dir {
                        format!("{}/", path.trim_end_matches('/'))
                    } else {
                        path.clone()
                    },
                    description: None,
                    data: Value::Null,
                }
            })
            .collect();
        Some(AutocompleteSuggestions {
            items,
            prefix: prefix_raw,
        })
    }

    fn search_files(&self, query: &str) -> Vec<(String, bool)> {
        if let Some(fd) = &self.fd_path {
            if let Some(results) = self.search_with_fd(fd, query) {
                return results;
            }
        }
        self.search_sync(query)
    }

    fn search_with_fd(&self, fd: &Path, query: &str) -> Option<Vec<(String, bool)>> {
        let segments: Vec<&str> = query.split('/').collect();
        let mut pattern = String::new();
        for (i, seg) in segments.iter().enumerate() {
            if i > 0 {
                pattern.push_str("[\\\\/]");
            }
            pattern.push_str(seg);
        }
        if query.ends_with('/') {
            pattern.push_str("[\\\\/]");
        }
        let mut cmd = std::process::Command::new(fd);
        if let Some(root) = self.roots().first() {
            cmd.arg("--base-directory").arg(root);
        }
        cmd.args([
            "--max-results",
            "20",
            "--type",
            "f",
            "--type",
            "d",
            "--follow",
            "--hidden",
            "--exclude",
            ".git",
            "--exclude",
            ".git/*",
            "--exclude",
            ".git/**",
        ]);
        if !self.include_gitignored_files {
            // fd respeita ignore por padrão; sem flag extra.
        } else {
            cmd.arg("--no-ignore-vcs");
        }
        if query.contains('/') {
            cmd.arg("--full-path");
        }
        cmd.arg(&pattern);
        let output = cmd.output().ok()?;
        if !output.status.success() && output.stdout.is_empty() {
            return None;
        }
        let text = String::from_utf8_lossy(&output.stdout);
        let mut scored: Vec<(i32, String, bool, usize)> = Vec::new();
        for line in text.lines() {
            let rel = line.trim().to_string();
            if rel.is_empty() {
                continue;
            }
            let full = self.base_path.join(&rel);
            let is_dir = is_dir_follow(&full);
            let score = score_file_match(&rel, query, is_dir);
            if score == 0 && !query.is_empty() {
                continue;
            }
            let depth = rel.matches('/').count();
            scored.push((score, rel, is_dir, depth));
        }
        scored.sort_by(|a, b| {
            b.0.cmp(&a.0)
                .then(a.3.cmp(&b.3))
                .then(a.1.len().cmp(&b.1.len()))
                .then(a.1.cmp(&b.1))
        });
        Some(
            scored
                .into_iter()
                .take(20)
                .map(|(_, p, d, _)| (p, d))
                .collect(),
        )
    }

    fn search_sync(&self, query: &str) -> Vec<(String, bool)> {
        let mut scored: Vec<(i32, String, bool, usize)> = Vec::new();
        for root in self.roots() {
            collect_sync(&root, &root, query, 0, &mut scored, 100);
        }
        scored.sort_by(|a, b| {
            b.0.cmp(&a.0)
                .then(a.3.cmp(&b.3))
                .then(a.1.len().cmp(&b.1.len()))
                .then(a.1.cmp(&b.1))
        });
        scored
            .into_iter()
            .take(20)
            .map(|(_, p, d, _)| (p, d))
            .collect()
    }

    fn slash_suggestions(&self, before: &str, force: bool) -> Option<AutocompleteSuggestions> {
        if force {
            return None;
        }
        let trimmed = before.trim_start();
        if !trimmed.starts_with('/') {
            return None;
        }
        if let Some(space_idx) = trimmed.find(char::is_whitespace) {
            // Comandos com argumentos.
            let name = &trimmed[1..space_idx];
            let arg_text = trimmed[space_idx..].trim_start();
            let cmd = self.commands.iter().find(|c| c.name == name)?;
            let f = cmd.get_argument_completions.as_ref()?;
            let items = f(arg_text)?;
            return Some(AutocompleteSuggestions {
                items,
                prefix: arg_text.to_string(),
            });
        }
        let prefix_name = &trimmed[1..];
        let bare_matches: Vec<&SlashCommand> = self
            .commands
            .iter()
            .filter(|c| {
                let bare = c.name.strip_prefix("skill:").unwrap_or(&c.name);
                !fuzzy_filter(&[bare.to_string()], prefix_name, &|s: &String| s.clone()).is_empty()
            })
            .collect();
        let mut items: Vec<AutocompleteItem> = Vec::new();
        let mut seen: Vec<String> = Vec::new();
        for c in &bare_matches {
            items.push(slash_item(c));
            seen.push(c.name.clone());
        }
        // Depois: matches só pelo nome completo (ex.: "skill:x" digitado).
        for c in &self.commands {
            if seen.contains(&c.name) {
                continue;
            }
            if !fuzzy_filter(
                std::slice::from_ref(&c.name),
                &trimmed[1..],
                &|s: &String| s.clone(),
            )
            .is_empty()
            {
                items.push(slash_item(c));
            }
        }
        Some(AutocompleteSuggestions {
            items,
            prefix: trimmed.to_string(),
        })
    }

    fn path_suggestions(&self, info: &TokenInfo, force: bool) -> Option<AutocompleteSuggestions> {
        let token_raw = strip_wrappers(&info.token);
        let (token, quoted) = if info.quoted_at {
            let inner = token_raw.trim_start_matches('@').trim_start_matches('"');
            let inner = inner.split('"').next().unwrap_or(inner);
            (inner.to_string(), true)
        } else if info.quoted_plain {
            let inner = token_raw.trim_start_matches('"');
            let inner = inner.split('"').next().unwrap_or(inner);
            (inner.to_string(), true)
        } else {
            (token_raw.to_string(), false)
        };
        let eligible = quoted
            || token.contains('/')
            || token.starts_with('.')
            || token.starts_with('~')
            || (force && token.is_empty());
        if !eligible {
            return None;
        }
        let items = get_file_suggestions(&self.base_path, &token, quoted);
        Some(AutocompleteSuggestions {
            items,
            prefix: if info.quoted_at {
                format!("@{}", token)
            } else {
                token.clone()
            },
        })
    }
}

fn slash_item(c: &SlashCommand) -> AutocompleteItem {
    let description = match (&c.argument_hint, &c.description) {
        (Some(hint), Some(desc)) => Some(format!("{} — {}", hint, desc)),
        (Some(hint), None) => Some(hint.clone()),
        (None, desc) => desc.clone(),
    };
    AutocompleteItem {
        value: c.name.clone(),
        label: format!("/{}", c.name),
        description,
        data: Value::Null,
    }
}

fn collect_sync(
    root: &Path,
    dir: &Path,
    query: &str,
    depth: usize,
    out: &mut Vec<(i32, String, bool, usize)>,
    cap: usize,
) {
    if out.len() >= cap || depth > 8 {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name == ".git" {
            continue;
        }
        let path = entry.path();
        let is_dir = is_dir_follow(&path);
        let rel = path
            .strip_prefix(root)
            .unwrap_or(&path)
            .to_string_lossy()
            .into_owned();
        let score = score_file_match(&rel, query, is_dir);
        if score > 0 || query.is_empty() {
            out.push((score, rel, is_dir, depth));
        }
        if is_dir {
            collect_sync(root, &path, query, depth + 1, out, cap);
        }
    }
}

fn expand_user(path: &str) -> PathBuf {
    if let Some(rest) = path.strip_prefix("~/") {
        if let Some(home) = std::env::var_os("HOME") {
            return PathBuf::from(home).join(rest);
        }
    }
    PathBuf::from(path)
}

fn get_file_suggestions(base: &Path, token: &str, quoted: bool) -> Vec<AutocompleteItem> {
    let (dir_part, name_pat) = match token.rfind('/') {
        Some(idx) => (&token[..=idx], &token[idx + 1..]),
        None => ("", token),
    };
    let read_dir: PathBuf = if dir_part.is_empty() {
        base.to_path_buf()
    } else if dir_part == "~/" {
        expand_user("~/")
    } else if let Some(rest) = dir_part.strip_prefix("~/") {
        expand_user(&format!("~/{}", rest))
    } else if Path::new(dir_part).is_absolute() {
        PathBuf::from(dir_part)
    } else {
        base.join(dir_part)
    };
    let Ok(entries) = std::fs::read_dir(&read_dir) else {
        return vec![];
    };
    let mut dirs: Vec<(String, bool)> = Vec::new();
    let pat_lower = name_pat.to_lowercase();
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if !name.to_lowercase().starts_with(&pat_lower) {
            continue;
        }
        let is_dir = is_dir_follow(&entry.path());
        dirs.push((name, is_dir));
    }
    dirs.sort_by(|a, b| {
        b.1.cmp(&a.1)
            .then_with(|| a.0.to_lowercase().cmp(&b.0.to_lowercase()))
    });
    dirs.into_iter()
        .map(|(name, is_dir)| {
            let mut value = format!("{}{}", dir_part, name);
            if is_dir {
                value.push('/');
            }
            let needs_quote = quoted || value.chars().any(|c| c == ' ' || c == '"' || c == '\'');
            let final_value = if needs_quote {
                format!("\"{}\"", value)
            } else {
                value.clone()
            };
            AutocompleteItem {
                value: final_value,
                label: if is_dir { format!("{}/", name) } else { name },
                description: None,
                data: Value::Null,
            }
        })
        .collect()
}

impl AutocompleteProvider for CombinedAutocompleteProvider {
    fn trigger_characters(&self) -> Vec<char> {
        vec!['$']
    }

    fn get_suggestions(
        &mut self,
        ctx: &AutocompleteContext,
        force: bool,
    ) -> Option<AutocompleteSuggestions> {
        let before = line_before_cursor(ctx);
        if let Some(s) = self.skill_suggestions(&before) {
            return Some(s);
        }
        let info = token_info(&before);
        if let Some(s) = self.at_suggestions(&info) {
            return Some(s);
        }
        if let Some(s) = self.slash_suggestions(&before, force) {
            return Some(s);
        }
        self.path_suggestions(&info, force)
    }

    fn apply_completion(
        &self,
        ctx: &AutocompleteContext,
        item: &AutocompleteItem,
        prefix: &str,
    ) -> (Vec<String>, usize, usize) {
        let before = line_before_cursor(ctx);
        let line = ctx.lines.get(ctx.cursor_line).cloned().unwrap_or_default();
        let after_cursor = line[ctx.cursor_col.min(line.len())..].to_string();
        let replace_start = before.len().saturating_sub(prefix.len());
        let mut insert = item.value.clone();
        let mut cursor_after_insert = true;

        if prefix.starts_with('$') {
            insert.push(' ');
        } else if prefix.starts_with('/') && !prefix[1..].contains('/') {
            // Slash command no nome: "/value "
            let before_prefix = before[..replace_start].trim();
            if before_prefix.is_empty() {
                insert = format!("/{} ", item.value);
            } else {
                insert = item.value.clone();
            }
        } else if prefix.starts_with('@') {
            let is_dir = insert.ends_with('/');
            if is_dir {
                cursor_after_insert = false; // antes da aspa de fechamento quando citado
            }
            if !is_dir {
                insert.push(' ');
            }
        }

        let before_part = &before[..replace_start];
        let mut new_line = format!("{}{}{}", before_part, insert, after_cursor);
        // Consome aspa duplicada de fechamento após o cursor.
        if after_cursor.starts_with('"') && insert.ends_with('"') && cursor_after_insert {
            let cut = before_part.len() + insert.len();
            new_line = format!("{}{}", &new_line[..cut], &new_line[cut + 1..]);
        }
        let cursor_byte = if cursor_after_insert {
            before_part.len() + insert.len()
        } else {
            before_part.len() + insert.len().saturating_sub(1)
        };
        let mut lines = ctx.lines.clone();
        if lines.is_empty() {
            lines.push(String::new());
        }
        let target_line = ctx.cursor_line.min(lines.len() - 1);
        lines[target_line] = new_line;
        (lines, ctx.cursor_line, cursor_byte)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ctx_for(text: &str, col: usize) -> AutocompleteContext {
        AutocompleteContext {
            lines: vec![text.to_string()],
            cursor_line: 0,
            cursor_col: col,
        }
    }

    #[test]
    fn slash_suggestions_and_apply() {
        let mut provider = CombinedAutocompleteProvider::new(
            vec![
                SlashCommand {
                    name: "model".into(),
                    description: Some("Switch model".into()),
                    argument_hint: None,
                    get_argument_completions: None,
                },
                SlashCommand {
                    name: "help".into(),
                    description: Some("Help".into()),
                    argument_hint: None,
                    get_argument_completions: None,
                },
            ],
            PathBuf::from("."),
            None,
            vec![],
            false,
        );
        let ctx = ctx_for("/mo", 3);
        let s = provider.get_suggestions(&ctx, false).expect("slash");
        assert!(s.items.iter().any(|i| i.value == "model"), "{s:?}");
        let (lines, line_no, col) = provider.apply_completion(&ctx, &s.items[0], &s.prefix);
        assert_eq!(lines[0], "/model ");
        assert_eq!((line_no, col), (0, 7));
    }

    #[test]
    fn skill_suggestions() {
        let mut provider = CombinedAutocompleteProvider::new(
            vec![SlashCommand {
                name: "skill:review".into(),
                description: None,
                argument_hint: None,
                get_argument_completions: None,
            }],
            PathBuf::from("."),
            None,
            vec![],
            false,
        );
        let s = provider
            .get_suggestions(&ctx_for("use $rev", 8), false)
            .expect("skill");
        assert!(s.items.iter().any(|i| i.value == "$review"), "{s:?}");
    }
}
