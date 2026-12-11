//! Port de `tui/src/commands.ts`: tabela de slash commands e execução.

use crate::backend_client::{
    ApprovalMode, ModelCatalogItem, NovidiaBackendClient, SessionDetail, SessionSummary,
    SkillCommandInfo,
};
use crate::format::{format_model_label, format_turn_diff_summary, MakeStyle};
use crate::update::{apply_backend_update_via_api, fetch_backend_update_status};
use std::path::Path;
use std::rc::Rc;
use std::sync::Arc;

#[derive(Debug, Clone)]
pub struct SlashCommandSpec {
    pub name: &'static str,
    pub aliases: &'static [&'static str],
    pub usage: &'static str,
    pub description: &'static str,
    pub arg_hints: Option<&'static str>,
}

pub const SLASH_COMMANDS: &[SlashCommandSpec] = &[
    SlashCommandSpec {
        name: "new",
        aliases: &[],
        usage: "/new [title]",
        description: "Create a new session in the current workspace",
        arg_hints: None,
    },
    SlashCommandSpec {
        name: "sessions",
        aliases: &["session"],
        usage: "/sessions [id]",
        description: "Open the session picker or switch to session <id>",
        arg_hints: None,
    },
    SlashCommandSpec {
        name: "model",
        aliases: &["m"],
        usage: "/model [id]",
        description: "Switch active model (or open model picker)",
        arg_hints: Some("orchestrator, glm, minimax, inkling, kimi"),
    },
    SlashCommandSpec {
        name: "skills",
        aliases: &[],
        usage: "/skills",
        description: "List skills available as /skill:<name>",
        arg_hints: None,
    },
    SlashCommandSpec {
        name: "mode",
        aliases: &["approval"],
        usage: "/mode [normal|accept_edits|yolo]",
        description: "View or change tool approval mode",
        arg_hints: Some("normal, accept_edits, yolo"),
    },
    SlashCommandSpec {
        name: "btw",
        aliases: &[],
        usage: "/btw <question>",
        description: "Ask a side question without interrupting the main session",
        arg_hints: None,
    },
    SlashCommandSpec {
        name: "plan",
        aliases: &[],
        usage: "/plan [on|off|task]",
        description: "Toggle plan mode or ask the agent to draft an implementation plan",
        arg_hints: Some("on, off"),
    },
    SlashCommandSpec {
        name: "goal",
        aliases: &[],
        usage: "/goal [objective|show|clear]",
        description: "Set, show or clear the current session goal",
        arg_hints: None,
    },
    SlashCommandSpec {
        name: "compact",
        aliases: &[],
        usage: "/compact",
        description: "Compact session conversation history",
        arg_hints: None,
    },
    SlashCommandSpec {
        name: "diff",
        aliases: &[],
        usage: "/diff",
        description: "Show file changes recorded in the current session",
        arg_hints: None,
    },
    SlashCommandSpec {
        name: "backend",
        aliases: &["status"],
        usage: "/backend",
        description: "Inspect shared Novidia backend status and orchestrator state",
        arg_hints: None,
    },
    SlashCommandSpec {
        name: "help",
        aliases: &["h", "?"],
        usage: "/help",
        description: "Show slash commands and keyboard shortcuts",
        arg_hints: None,
    },
    SlashCommandSpec {
        name: "update",
        aliases: &[],
        usage: "/update [apply]",
        description: "Check or apply Novidia backend updates",
        arg_hints: None,
    },
    SlashCommandSpec {
        name: "quit",
        aliases: &["exit", "q"],
        usage: "/quit",
        description: "Exit the Novidia CLI",
        arg_hints: None,
    },
];

#[derive(Debug, Clone)]
pub struct ParsedSlashCommand {
    pub name: String,
    pub args: String,
    pub raw: String,
}

pub fn parse_slash_command(input: &str) -> Option<ParsedSlashCommand> {
    let trimmed = input.trim();
    if !trimmed.starts_with('/') {
        return None;
    }
    if trimmed == "/" {
        return Some(ParsedSlashCommand {
            name: "help".to_string(),
            args: String::new(),
            raw: trimmed.to_string(),
        });
    }
    let body = &trimmed[1..];
    let (name_part, args) = match body.find(char::is_whitespace) {
        Some(idx) => (&body[..idx], body[idx..].trim().to_string()),
        None => (body, String::new()),
    };
    Some(ParsedSlashCommand {
        name: name_part.to_lowercase(),
        args,
        raw: trimmed.to_string(),
    })
}

pub fn find_slash_command_spec(name: &str) -> Option<&'static SlashCommandSpec> {
    let lower = name.to_lowercase();
    SLASH_COMMANDS
        .iter()
        .find(|spec| spec.name == lower || spec.aliases.iter().any(|a| *a == lower))
}

pub fn match_slash_commands(input: &str) -> Vec<&'static SlashCommandSpec> {
    let trimmed = input.trim_start();
    if !trimmed.starts_with('/') {
        return vec![];
    }
    let prefix = trimmed[1..]
        .split_whitespace()
        .next()
        .unwrap_or("")
        .to_lowercase();
    if prefix.is_empty() {
        return SLASH_COMMANDS.iter().collect();
    }
    SLASH_COMMANDS
        .iter()
        .filter(|spec| {
            spec.name.starts_with(&prefix) || spec.aliases.iter().any(|a| a.starts_with(&prefix))
        })
        .collect()
}

pub fn format_help_text() -> String {
    let mut lines: Vec<String> = vec!["Slash Commands:".to_string()];
    for spec in SLASH_COMMANDS {
        lines.push(format!("  {:<34} {}", spec.usage, spec.description));
    }
    lines.push(String::new());
    lines.push("Keyboard Shortcuts:".to_string());
    lines.push("  Shift+Tab     Cycle approval mode (Normal -> Accept Edits -> YOLO)".to_string());
    lines.push(
        "  Alt+M         Open model picker (Ctrl+M with extended keyboard support)".to_string(),
    );
    lines.push("  Ctrl+C        Cancel active turn (press again / when idle to exit)".to_string());
    lines.push("  Ctrl+L        Redraw screen".to_string());
    lines.push("  Ctrl+V        Paste clipboard text or attach a PNG".to_string());
    lines.push("  Esc           Remove the last attached image from the draft".to_string());
    lines.push("  Shift+Enter   Insert newline in prompt (or Alt+Enter / Ctrl+J)".to_string());
    lines.push("  Tab           Complete a slash command or mention".to_string());
    lines.push("  @file         Mention a workspace file".to_string());
    lines.push("  $skill        Mention a skill".to_string());
    lines.join("\n")
}

// ---------------------------------------------------------------------------
// Contexto e execução
// ---------------------------------------------------------------------------

pub struct SlashCommandContext {
    pub client: Arc<NovidiaBackendClient>,
    pub cwd: String,
    pub session_id: String,
    pub model: String,
    pub approval_mode: ApprovalMode,
    pub plan_mode: bool,
    pub goal: Option<String>,
    pub color: bool,
    pub available_models: Vec<ModelCatalogItem>,
    pub available_skills: Vec<SkillCommandInfo>,
    pub refresh_skills: Option<Rc<dyn Fn() -> Vec<SkillCommandInfo>>>,
    pub set_session: Rc<dyn Fn(SessionDetail)>,
    pub set_model: Rc<dyn Fn(String)>,
    pub set_approval_mode: Rc<dyn Fn(ApprovalMode)>,
    pub set_plan_mode: Rc<dyn Fn(bool)>,
    pub set_goal: Rc<dyn Fn(Option<String>)>,
    pub print: Rc<dyn Fn(&str)>,
    pub print_error: Rc<dyn Fn(&str)>,
    pub open_session_picker: Option<Rc<dyn Fn(Vec<SessionSummary>)>>,
    pub open_model_picker: Option<Rc<dyn Fn()>>,
    pub quit: Option<Rc<dyn Fn()>>,
    pub on_session_message_sent: Option<Rc<dyn Fn()>>,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct SlashCommandResult {
    pub handled: bool,
    pub should_quit: bool,
}

fn err_string<E: std::fmt::Display>(e: E) -> String {
    e.to_string()
}

pub fn execute_slash_command(
    ctx: &SlashCommandContext,
    input: &str,
) -> Result<SlashCommandResult, String> {
    let Some(parsed) = parse_slash_command(input) else {
        return Ok(SlashCommandResult::default());
    };
    let name = parsed.name.clone();
    let args = parsed.args.clone();

    // skill:<name> antes da busca na tabela.
    if let Some(skill_name) = name.strip_prefix("skill:") {
        let skill_name = skill_name.to_string();
        let mut skills = ctx.available_skills.clone();
        if skills.is_empty() {
            if let Some(f) = &ctx.refresh_skills {
                skills = f();
            } else {
                skills = ctx.client.list_skills(Some(&ctx.cwd)).map_err(err_string)?;
            }
        }
        if !skills.iter().any(|s| s.name == skill_name) {
            (ctx.print_error)(&format!(
                "Skill \"{}\" is unavailable. Run /skills to refresh the list.",
                skill_name
            ));
            return Ok(SlashCommandResult {
                handled: true,
                should_quit: false,
            });
        }
        let text = if args.is_empty() {
            format!("/skill:{}", skill_name)
        } else {
            format!("/skill:{} {}", skill_name, args)
        };
        ctx.client
            .send_message(
                &ctx.session_id,
                &text,
                Some(&ctx.model),
                Some(ctx.plan_mode),
                &[],
            )
            .map_err(err_string)?;
        if let Some(cb) = &ctx.on_session_message_sent {
            cb();
        }
        return Ok(SlashCommandResult {
            handled: true,
            should_quit: false,
        });
    }

    let Some(spec) = find_slash_command_spec(&name) else {
        (ctx.print_error)(&format!(
            "Unknown command \"/{}\". Type /help for available commands.",
            name
        ));
        return Ok(SlashCommandResult {
            handled: true,
            should_quit: false,
        });
    };

    match spec.name {
        "skills" => {
            let skills = match &ctx.refresh_skills {
                Some(f) => f(),
                None => ctx.client.list_skills(Some(&ctx.cwd)).map_err(err_string)?,
            };
            if skills.is_empty() {
                (ctx.print)("No interactive skills available.");
            } else {
                let text = skills
                    .iter()
                    .map(|s| format!("  /skill:{}  {}", s.name, s.description))
                    .collect::<Vec<_>>()
                    .join("\n");
                (ctx.print)(&text);
            }
        }
        "help" => {
            (ctx.print)(&format_help_text());
        }
        "quit" => {
            if let Some(cb) = &ctx.quit {
                cb();
            }
            return Ok(SlashCommandResult {
                handled: true,
                should_quit: true,
            });
        }
        "new" => {
            let title = if args.is_empty() {
                None
            } else {
                Some(args.as_str())
            };
            let created = ctx
                .client
                .create_session(title, Some(&ctx.model), Some(&ctx.cwd))
                .map_err(err_string)?;
            (ctx.print)(&format!(
                "Started new session {} ({})",
                created.id, created.title
            ));
            (ctx.set_session)(created);
        }
        "sessions" => {
            execute_sessions(ctx, &args)?;
        }
        "model" => {
            if args.is_empty() {
                if let Some(cb) = &ctx.open_model_picker {
                    cb();
                } else {
                    let models = effective_models(ctx);
                    let mut text = format!(
                        "Active model: {} ({})",
                        format_model_label(&ctx.model),
                        ctx.model
                    );
                    text.push_str("\nAvailable models:");
                    for m in &models {
                        text.push_str(&format!(
                            "\n  {} {} ({})",
                            if m.id == ctx.model { "*" } else { " " },
                            m.id,
                            m.name
                        ));
                    }
                    (ctx.print)(&text);
                }
            } else {
                let resolved = crate::backend_client::resolve_model_alias(&args);
                let label = format_model_label(&resolved);
                (ctx.set_model)(resolved.clone());
                (ctx.print)(&format!("Active model set to {} ({})", label, resolved));
            }
        }
        "mode" => {
            let style = MakeStyle::new(ctx.color);
            if args.is_empty() {
                (ctx.print)(&format!(
                    "Approval mode: {} ({})\nUsage: /mode normal | accept_edits | yolo",
                    crate::format::format_approval_mode_badge(ctx.approval_mode, &style),
                    ctx.approval_mode.as_str()
                ));
            } else if args.to_lowercase() == "next" {
                let updated = ctx
                    .client
                    .cycle_approval_mode(Some(ctx.approval_mode))
                    .map_err(err_string)?;
                (ctx.set_approval_mode)(updated);
                (ctx.print)(&format!(
                    "Approval mode set to {}",
                    crate::format::format_approval_mode_badge(updated, &style)
                ));
            } else {
                match crate::backend_client::normalize_approval_mode(&args) {
                    None => {
                        (ctx.print_error)(&format!(
                            "Invalid mode \"{}\". Choose normal, accept_edits, or yolo.",
                            args
                        ));
                    }
                    Some(mode) => {
                        let updated = ctx.client.set_approval_mode(mode).map_err(err_string)?;
                        (ctx.set_approval_mode)(updated);
                        (ctx.print)(&format!(
                            "Approval mode set to {}",
                            crate::format::format_approval_mode_badge(updated, &style)
                        ));
                    }
                }
            }
        }
        "update" => {
            let arg = args.trim().to_lowercase();
            if arg == "apply" || arg == "--apply" {
                let result = apply_backend_update_via_api(&ctx.client.base_url, None);
                if result.ok {
                    (ctx.print)(&format!(
                        "Backend updated: v{} -> v{}{}",
                        result.from.as_deref().unwrap_or("?"),
                        result.to.as_deref().unwrap_or("?"),
                        if result.restart_required {
                            " (restarting...)"
                        } else {
                            ""
                        }
                    ));
                } else {
                    (ctx.print_error)(&format!(
                        "Update failed: {}",
                        result.error.as_deref().unwrap_or("unknown error")
                    ));
                }
            } else {
                let force = arg == "force" || arg == "--force";
                match fetch_backend_update_status(&ctx.client.base_url, force) {
                    None => (ctx.print_error)("Could not reach backend /api/update/status."),
                    Some(status) => {
                        if let Some(error) = &status.error {
                            (ctx.print_error)(&format!("Update check failed: {}", error));
                        } else if status.update_available {
                            (ctx.print)(&format!(
                                "Update available: {}. Run /update apply or novidia update.",
                                status.tag.as_deref().unwrap_or("?")
                            ));
                        } else {
                            (ctx.print)(&format!(
                                "Novidia is up to date (v{}).",
                                status.current.as_deref().unwrap_or("?")
                            ));
                        }
                    }
                }
            }
        }
        "btw" => {
            if args.is_empty() {
                (ctx.print_error)("Usage: /btw <question>");
            } else {
                let res = ctx
                    .client
                    .ask_btw(&ctx.session_id, &args, Some(&ctx.model))
                    .map_err(err_string)?;
                let prefix = match &res.model {
                    Some(m) => format!("[btw ({})] ", format_model_label(m)),
                    None => "[btw] ".to_string(),
                };
                (ctx.print)(&format!("{}{}", prefix, res.answer));
            }
        }
        "plan" => {
            let arg = args.trim();
            if arg.is_empty() {
                let next = !ctx.plan_mode;
                (ctx.set_plan_mode)(next);
                (ctx.print)(&format!(
                    "Plan mode {}.",
                    if next {
                        "enabled (read-only planning guidance)"
                    } else {
                        "disabled"
                    }
                ));
            } else if arg == "on" {
                (ctx.set_plan_mode)(true);
                (ctx.print)("Plan mode enabled.");
            } else if arg == "off" || arg == "clear" {
                (ctx.set_plan_mode)(false);
                (ctx.print)("Plan mode disabled.");
            } else {
                (ctx.set_plan_mode)(true);
                ctx.client
                    .send_message(&ctx.session_id, arg, Some(&ctx.model), Some(true), &[])
                    .map_err(err_string)?;
                if let Some(cb) = &ctx.on_session_message_sent {
                    cb();
                }
            }
        }
        "goal" => {
            let arg = args.trim();
            if arg.is_empty() || arg == "show" {
                match &ctx.goal {
                    Some(g) => (ctx.print)(&format!("Goal: {}", g)),
                    None => (ctx.print)("No goal set. Usage: /goal <objective>"),
                }
            } else if arg == "clear" || arg == "off" {
                (ctx.set_goal)(None);
                (ctx.print)("Goal cleared.");
                ctx.client
                    .send_message(
                        &ctx.session_id,
                        "Encerre o objetivo atual da sessão: chame set_goal no objetivo corrente com status \"paused\" e confirme. Não defina um objetivo novo.",
                        Some(&ctx.model),
                        None,
                        &[],
                    )
                    .map_err(err_string)?;
                if let Some(cb) = &ctx.on_session_message_sent {
                    cb();
                }
            } else {
                (ctx.set_goal)(Some(arg.to_string()));
                (ctx.print)(&format!("Goal set: {}", arg));
                let message = format!(
                    "Defina o objetivo atual da sessão usando a tool set_goal com objective {} e critérios derivados dele (status \"active\"). Depois prossiga com o trabalho para atingir esse objetivo, registrando progresso com evidência real.",
                    serde_json::to_string(arg).unwrap_or_else(|_| format!("\"{}\"", arg))
                );
                ctx.client
                    .send_message(&ctx.session_id, &message, Some(&ctx.model), None, &[])
                    .map_err(err_string)?;
                if let Some(cb) = &ctx.on_session_message_sent {
                    cb();
                }
            }
        }
        "compact" => {
            ctx.client
                .send_message(&ctx.session_id, "/compact", Some(&ctx.model), None, &[])
                .map_err(err_string)?;
            if let Some(cb) = &ctx.on_session_message_sent {
                cb();
            }
            (ctx.print)("Requested session compaction…");
        }
        "diff" => {
            let res = ctx
                .client
                .get_session_diffs(&ctx.session_id)
                .map_err(err_string)?;
            (ctx.print)(&format_turn_diff_summary(&res.diffs, ctx.color, true));
        }
        "backend" => {
            let info = ctx.client.get_backend_info().map_err(err_string)?;
            let state = ctx.client.get_backend_state().ok();
            let mut lines = vec![
                format!("Backend URL:   {}", info.url),
                format!(
                    "Backend PID:   {}",
                    if info.pid != 0 {
                        info.pid.to_string()
                    } else {
                        "unknown".to_string()
                    }
                ),
                format!("Version:       {}", info.version),
                format!(
                    "Rust Host:     {}",
                    if info.host_connected {
                        format!("connected ({})", info.host_url.as_deref().unwrap_or(""))
                    } else {
                        "disconnected".to_string()
                    }
                ),
            ];
            if let Some(state) = &state {
                let accounts = state
                    .get("accounts")
                    .and_then(|a| a.as_array())
                    .map_or(0, |a| a.len());
                let active = state
                    .get("activeRequests")
                    .or_else(|| state.get("active_requests"))
                    .and_then(|a| a.as_array())
                    .map_or(0, |a| a.len());
                lines.push(format!("Accounts:      {}", accounts));
                lines.push(format!("Active Reqs:   {}", active));
                if let Some(orch) = state.get("orchestrator") {
                    let strategy = orch
                        .get("config")
                        .and_then(|c| c.get("strategy"))
                        .and_then(|v| v.as_str())
                        .unwrap_or("balanced");
                    let leader = orch
                        .get("summary")
                        .and_then(|s| s.get("leader"))
                        .and_then(|v| v.as_str())
                        .unwrap_or("auto");
                    lines.push(format!(
                        "Orchestrator:  strategy={}, leader={}",
                        strategy, leader
                    ));
                }
            }
            (ctx.print)(&lines.join("\n"));
        }
        _ => return Ok(SlashCommandResult::default()),
    }
    Ok(SlashCommandResult {
        handled: true,
        should_quit: false,
    })
}

fn effective_models(ctx: &SlashCommandContext) -> Vec<ModelCatalogItem> {
    if ctx.available_models.is_empty() {
        crate::backend_client::default_models()
    } else {
        ctx.available_models.clone()
    }
}

fn execute_sessions(ctx: &SlashCommandContext, args: &str) -> Result<(), String> {
    let target = args.trim().to_string();
    let numeric_target: Option<usize> =
        if !target.is_empty() && target.chars().all(|c| c.is_ascii_digit()) {
            target.parse().ok()
        } else {
            None
        };

    if target.is_empty() || numeric_target.is_some() {
        let summaries = ctx
            .client
            .list_sessions(Some(&ctx.cwd))
            .map_err(err_string)?;
        #[derive(Clone)]
        struct Enriched {
            summary: SessionSummary,
            activity: i64,
            detail_title: Option<String>,
        }
        let mut enriched: Vec<Enriched> = Vec::new();
        for summary in &summaries {
            let detail = if summary.message_count.unwrap_or(0) > 0 {
                ctx.client.get_session(&summary.id).ok()
            } else {
                None
            };
            let mut activity = crate::backend_client::parse_rfc3339_to_epoch(
                summary
                    .updated_at
                    .as_deref()
                    .or(summary.created_at.as_deref())
                    .unwrap_or(""),
            );
            if let Some(d) = &detail {
                for msg in d.messages.iter().rev() {
                    if msg.role == "user" || msg.role == "assistant" {
                        let t = crate::backend_client::parse_rfc3339_to_epoch(
                            msg.created_at.as_deref().unwrap_or(""),
                        );
                        if t > 0 {
                            activity = t;
                        }
                        break;
                    }
                }
            }
            let detail_title = detail.as_ref().map(|d| d.title.clone());
            let mut summary = summary.clone();
            if let Some(d) = &detail {
                if target.is_empty() && ctx.open_session_picker.is_some() {
                    if let Ok(named) = ctx.client.name_session_from_prompt(&summary, Some(d)) {
                        summary = named;
                    }
                }
            }
            enriched.push(Enriched {
                summary,
                activity,
                detail_title,
            });
        }
        enriched.sort_by_key(|e| std::cmp::Reverse(e.activity));

        if target.is_empty() {
            if let Some(picker) = &ctx.open_session_picker {
                let filtered: Vec<SessionSummary> = enriched
                    .iter()
                    .filter(|e| {
                        e.summary.message_count.unwrap_or(0) > 0
                            && (!e.summary.archived.unwrap_or(false)
                                || e.summary.id == ctx.session_id)
                    })
                    .map(|e| e.summary.clone())
                    .collect();
                picker(filtered);
                return Ok(());
            }
        }

        if enriched.is_empty() {
            (ctx.print)(&format!(
                "No sessions found for workspace {}. Use /new to create one.",
                ctx.cwd
            ));
            return Ok(());
        }

        if let Some(n) = numeric_target {
            if n >= 1 && n <= enriched.len() {
                let id = enriched[n - 1].summary.id.clone();
                let detail = ctx.client.get_session(&id).map_err(err_string)?;
                let title = if detail.title.is_empty() {
                    "Untitled".to_string()
                } else {
                    detail.title.clone()
                };
                let count = detail.messages.len();
                (ctx.set_session)(detail);
                (ctx.print)(&format!(
                    "Switched to session {} ({}) [{} messages]",
                    id, title, count
                ));
                return Ok(());
            }
        }

        let base = Path::new(&ctx.cwd)
            .file_name()
            .map(|s| s.to_string_lossy().into_owned())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| ctx.cwd.clone());
        let mut text = format!("Sessions for {}:", base);
        for (i, e) in enriched.iter().enumerate() {
            let marker = if e.summary.id == ctx.session_id {
                "*"
            } else {
                " "
            };
            let count = e.summary.message_count.unwrap_or(0);
            text.push_str(&format!(
                "\n  {} [{}] {}  {}  ({}, {} msgs)",
                marker,
                i + 1,
                e.summary.id,
                if e.summary.title.is_empty() {
                    "Untitled"
                } else {
                    &e.summary.title
                },
                e.summary.state,
                count
            ));
            let _ = &e.detail_title;
        }
        text.push_str("\nUse /sessions <id or #> to switch.");
        (ctx.print)(&text);
        return Ok(());
    }

    // Alvo literal por id.
    let detail = ctx.client.get_session(&target).map_err(err_string)?;
    let title = if detail.title.is_empty() {
        "Untitled".to_string()
    } else {
        detail.title.clone()
    };
    let count = detail.messages.len();
    (ctx.set_session)(detail);
    (ctx.print)(&format!(
        "Switched to session {} ({}) [{} messages]",
        target, title, count
    ));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_and_match() {
        let p = parse_slash_command("  /Model glm ").unwrap();
        assert_eq!(p.name, "model");
        assert_eq!(p.args, "glm");
        assert_eq!(parse_slash_command("/").unwrap().name, "help");
        assert!(parse_slash_command("hello").is_none());
        let m = match_slash_commands("/mo");
        assert!(m.iter().any(|s| s.name == "model"));
        assert!(find_slash_command_spec("m").is_some());
        let help = format_help_text();
        assert!(help.contains("Slash Commands:"));
        assert!(help.contains("/new [title]"));
        assert!(help.contains("Shift+Tab"));
    }
}
