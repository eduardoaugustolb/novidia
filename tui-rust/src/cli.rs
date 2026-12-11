//! Port de `tui/src/index.ts`: parse de args, help, one-shot e entrypoint.

use crate::backend_client::{
    normalize_approval_mode, resolve_model_alias, ApprovalMode, NovidiaBackendClient, SseOut,
};
use crate::format::{
    format_approval_prompt, format_tool_call_card, format_tool_result_card,
    format_turn_diff_summary,
};
use crate::workspace_preferences::{
    read_workspace_preferences, write_workspace_preferences, WorkspacePreferences,
};
use serde_json::Value;
use std::io::{IsTerminal, Read, Write};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Default)]
pub struct CliArgs {
    pub help: bool,
    pub version: bool,
    pub update: bool,
    pub update_check: bool,
    pub update_backend: bool,
    pub prompt: Option<String>,
    pub model: Option<String>,
    pub mode: Option<ApprovalMode>,
    pub session_id: Option<String>,
    pub resume: bool,
    pub backend_url: Option<String>,
    pub auto_spawn: bool,
}

pub fn parse_cli_args(argv: &[String]) -> Result<CliArgs, String> {
    let mut parsed = CliArgs {
        auto_spawn: true,
        ..Default::default()
    };
    let mut positional: Vec<String> = Vec::new();
    let mut i = 0usize;
    let next_value = |argv: &[String], i: &mut usize, arg: &str| -> Result<String, String> {
        *i += 1;
        argv.get(*i)
            .cloned()
            .ok_or_else(|| format!("Missing value after {}", arg))
    };
    while i < argv.len() {
        let arg = argv[i].clone();
        match arg.as_str() {
            "--help" | "-h" => parsed.help = true,
            "--version" | "-v" => parsed.version = true,
            "--update" => parsed.update = true,
            "--check" => parsed.update_check = true,
            "--resume" | "-r" => parsed.resume = true,
            "--no-spawn" => parsed.auto_spawn = false,
            "--prompt" | "-p" => {
                parsed.prompt = Some(next_value(argv, &mut i, &arg)?);
            }
            "--model" | "-m" => {
                let v = next_value(argv, &mut i, &arg)?;
                parsed.model = Some(resolve_model_alias(&v));
            }
            "--mode" => {
                let v = next_value(argv, &mut i, &arg).unwrap_or_default();
                parsed.mode = Some(normalize_approval_mode(&v).ok_or_else(|| {
                    format!(
                        "Invalid --mode \"{}\". Use normal, accept_edits, or yolo.",
                        v
                    )
                })?);
            }
            "--session" | "-s" => {
                parsed.session_id = Some(next_value(argv, &mut i, &arg)?);
            }
            "--backend" => match argv.get(i + 1) {
                Some(next) if !next.starts_with('-') => {
                    i += 1;
                    parsed.backend_url = Some(next.clone());
                }
                _ => parsed.update_backend = true,
            },
            _ => {
                if let Some(v) = arg.strip_prefix("--prompt=") {
                    parsed.prompt = Some(v.to_string());
                } else if let Some(v) = arg.strip_prefix("--model=") {
                    parsed.model = Some(resolve_model_alias(v));
                } else if let Some(v) = arg.strip_prefix("--mode=") {
                    parsed.mode = Some(normalize_approval_mode(v).ok_or_else(|| {
                        format!(
                            "Invalid --mode \"{}\". Use normal, accept_edits, or yolo.",
                            v
                        )
                    })?);
                } else if let Some(v) = arg.strip_prefix("--session=") {
                    parsed.session_id = Some(v.to_string());
                } else if let Some(v) = arg.strip_prefix("--backend=") {
                    parsed.backend_url = Some(v.to_string());
                } else if arg.starts_with('-') {
                    return Err(format!("Unknown option: {}", arg));
                } else {
                    positional.push(arg.clone());
                }
            }
        }
        i += 1;
    }
    if parsed.prompt.is_none() && !positional.is_empty() {
        if positional.len() == 1 && positional[0] == "update" {
            parsed.update = true;
        } else {
            parsed.prompt = Some(positional.join(" "));
        }
    }
    Ok(parsed)
}

pub fn read_cli_version() -> String {
    if let Ok(v) = std::env::var("NOVIDIA_VERSION") {
        if !v.trim().is_empty() {
            return v.trim().to_string();
        }
    }
    env!("CARGO_PKG_VERSION").to_string()
}

pub fn format_cli_help() -> String {
    "Novidia Interactive CLI\n\
\n\
Usage:\n\
  novidia-tui-rust [options]\n\
  novidia-tui-rust --prompt \"<message>\" [options]\n\
\n\
Options:\n\
  -p, --prompt <text>     Run a single prompt non-interactively and exit\n\
  -m, --model <id>        Model ID or alias (orchestrator, glm, minimax, inkling, kimi)\n\
      --mode <mode>       Approval mode: normal | accept_edits | yolo\n\
  -s, --session <id>      Attach to an existing session ID\n\
  -r, --resume            Resume the most recent session for the current directory\n\
      --backend <url>     Connect to a specific Novidia backend URL\n\
      --no-spawn          Fail instead of auto-starting the shared local backend\n\
  -h, --help              Show this help message\n\
  -v, --version           Show version\n\
\n\
Interactive Keys:\n\
  Shift+Tab               Cycle approval mode (Normal -> Accept Edits -> YOLO)\n\
  Alt+M                   Open model picker (Ctrl+M with extended keyboard support)\n\
  Ctrl+C                  Cancel active turn or exit\n\
  Ctrl+L                  Redraw screen\n\
  Ctrl+V                  Paste clipboard text or attach a PNG\n\
  Esc                     Remove the last attached image from the draft\n\
  Shift+Enter             Insert newline (or Alt+Enter / Ctrl+J)\n\
\n\
Slash Commands:\n\
  /new, /sessions, /model, /skills, /skill:<name>, /mode, /btw, /plan,\n\
  /compact, /diff, /backend, /update, /help, /quit\n"
        .to_string()
}

pub fn run_one_shot_prompt(
    client: &Arc<NovidiaBackendClient>,
    session_id: &str,
    prompt: &str,
    model: &str,
    timeout_ms: u64,
) -> Result<(), String> {
    let use_color =
        std::io::stdout().is_terminal() && std::env::var("NO_COLOR").map_or(true, |v| v.is_empty());
    let (tx, rx) = mpsc::channel::<SseOut>();
    let subscription = client.subscribe_events(tx.clone());
    let sent = Arc::new(AtomicBool::new(false));
    let _client2 = client.clone();
    let _session_id_owned = session_id.to_string();
    let _prompt_owned = prompt.to_string();
    let _model_owned = model.to_string();
    let _sent2 = sent.clone();
    // Fallback de 1,5s (equivalente ao setTimeout do TS).
    {
        let tx_timer = tx.clone();
        let client_t = client.clone();
        let sid = session_id.to_string();
        let p = prompt.to_string();
        let m = model.to_string();
        let sent_t = sent.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(1500));
            if !sent_t.swap(true, Ordering::Relaxed) {
                if let Err(e) = client_t.send_message(&sid, &p, Some(&m), None, &[]) {
                    let _ = tx_timer.send(SseOut::Error(format!("__send_failed__:{}", e.message)));
                }
            }
        });
    }

    let mut turn_diffs: Vec<crate::backend_client::FileDiffEntry> = Vec::new();
    let mut saw_newline = true;
    let deadline = Instant::now() + Duration::from_millis(timeout_ms);
    let mut result: Result<(), String> = Err("Timed out waiting for response.".to_string());
    let mut stdout = std::io::stdout();
    let mut stderr = std::io::stderr();

    'outer: loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            break;
        }
        let item = match rx.recv_timeout(remaining.min(Duration::from_millis(500))) {
            Ok(v) => v,
            Err(mpsc::RecvTimeoutError::Timeout) => continue,
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        };
        match item {
            SseOut::Connected => {
                if !sent.swap(true, Ordering::Relaxed) {
                    if let Err(e) = client.send_message(session_id, prompt, Some(model), None, &[])
                    {
                        let _ = writeln!(stderr, "Failed to send prompt: {}", e.message);
                        result = Err(e.message);
                        break 'outer;
                    }
                }
            }
            SseOut::Error(msg) => {
                if let Some(e) = msg.strip_prefix("__send_failed__:") {
                    let _ = writeln!(stderr, "Failed to send prompt: {}", e);
                    result = Err(e.to_string());
                    break 'outer;
                }
                let _ = writeln!(stderr, "SSE warning: {}", msg);
            }
            SseOut::Status(_) => {}
            SseOut::Event(event) => {
                let ty = event.event_type.as_str();
                if let Some(sid) = &event.session_id {
                    if sid != session_id && !ty.starts_with("approval.") {
                        continue;
                    }
                }
                let data = &event.data;
                let dstr = |keys: &[&str]| -> Option<String> {
                    for k in keys {
                        if let Some(Value::String(s)) = data.get(*k) {
                            if !s.is_empty() {
                                return Some(s.clone());
                            }
                        }
                    }
                    None
                };
                match ty {
                    "assistant.delta" => {
                        let text = dstr(&["text", "delta"]).unwrap_or_default();
                        if !text.is_empty() {
                            let _ = write!(stdout, "{}", text);
                            let _ = stdout.flush();
                            saw_newline = text.ends_with('\n');
                        }
                    }
                    "tool.called" => {
                        if !saw_newline {
                            let _ = writeln!(stdout);
                        }
                        let name = dstr(&["name", "tool"]).unwrap_or_else(|| "tool".to_string());
                        let card = format_tool_call_card(
                            &name,
                            data.get("arguments").unwrap_or(&Value::Null),
                            data.get("summary"),
                            use_color,
                        );
                        let _ = writeln!(stdout, "{}", card);
                        saw_newline = true;
                    }
                    "tool.result" => {
                        let is_error = data
                            .get("isError")
                            .or_else(|| data.get("is_error"))
                            .and_then(|v| v.as_bool())
                            .unwrap_or(false);
                        let text = dstr(&["text", "content"]).unwrap_or_default();
                        let card = format_tool_result_card(None, is_error, &text, None, use_color);
                        let _ = writeln!(stdout, "{}", card);
                        saw_newline = true;
                    }
                    "turn.diff" => {
                        turn_diffs.push(crate::backend_client::FileDiffEntry {
                            path: dstr(&["path"]).unwrap_or_default(),
                            operation: dstr(&["operation"]).unwrap_or_else(|| "edit".to_string()),
                            added: data.get("added").and_then(|v| v.as_f64()).unwrap_or(0.0),
                            removed: data.get("removed").and_then(|v| v.as_f64()).unwrap_or(0.0),
                            patch: dstr(&["patch"]).unwrap_or_default(),
                            call_id: dstr(&["callId", "call_id"]),
                            created_at: dstr(&["createdAt", "created_at"]),
                        });
                    }
                    "approval.requested" => {
                        let approval = crate::backend_client::PendingApproval {
                            id: dstr(&["id", "approvalId"]).unwrap_or_default(),
                            tool: dstr(&["tool"]).unwrap_or_else(|| "tool".to_string()),
                            arguments: data
                                .get("arguments")
                                .cloned()
                                .unwrap_or_else(|| serde_json::json!({})),
                            created_at: dstr(&["createdAt"]).or_else(|| event.at.clone()),
                            session_id: dstr(&["sessionId"]).or_else(|| event.session_id.clone()),
                            call_id: dstr(&["callId"]),
                            human_title: dstr(&["humanTitle", "human_title"]),
                            human_description: dstr(&["humanDescription", "human_description"]),
                            target: dstr(&["target"]),
                            risk_level: dstr(&["riskLevel", "risk_level"]),
                            diff_stats: data
                                .get("diffStats")
                                .or_else(|| data.get("diff_stats"))
                                .and_then(crate::format::normalize_diff_stats),
                        };
                        let rendered = format_approval_prompt(&approval, false, true, None);
                        let _ = writeln!(stderr, "\n{}", rendered);
                        let _ = writeln!(
                            stderr,
                            "Non-interactive mode cannot confirm approvals; denying request. Re-run with --mode yolo or approve in Desktop."
                        );
                        if !approval.id.is_empty() {
                            let c = client.clone();
                            let id = approval.id.clone();
                            let sid = session_id.to_string();
                            std::thread::spawn(move || {
                                let _ = c.resolve_approval(
                                    &id,
                                    crate::backend_client::ApprovalDecision::Deny,
                                    Some(&sid),
                                );
                            });
                        }
                    }
                    "command.result" => {
                        if let Some(text) = dstr(&["text"]) {
                            let _ = writeln!(stdout, "{}", text);
                            saw_newline = true;
                        }
                    }
                    "assistant.done" | "agent.done" | "agent.finished" => {
                        result = Ok(());
                        break 'outer;
                    }
                    "agent.error" => {
                        let msg = dstr(&["message", "error"])
                            .unwrap_or_else(|| "Agent error".to_string());
                        let _ = writeln!(stderr, "\nError: {}", msg);
                        result = Err(msg);
                        break 'outer;
                    }
                    _ => {}
                }
            }
        }
    }

    subscription.close();
    if !saw_newline {
        let _ = writeln!(stdout);
    }
    if !turn_diffs.is_empty() {
        let _ = writeln!(
            stdout,
            "{}",
            format_turn_diff_summary(&turn_diffs, use_color, false)
        );
    }
    let _ = stdout.flush();
    result
}

fn read_piped_stdin() -> Option<String> {
    if std::io::stdin().is_terminal() {
        return None;
    }
    let mut text = String::new();
    if std::io::stdin().read_to_string(&mut text).is_err() {
        return None;
    }
    let trimmed = text.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_string())
    }
}

static SIGTERM_REQUESTED: AtomicBool = AtomicBool::new(false);

extern "C" fn handle_term_signal(_sig: i32) {
    SIGTERM_REQUESTED.store(true, Ordering::Relaxed);
}

pub fn main() -> i32 {
    let argv: Vec<String> = std::env::args().skip(1).collect();
    let args = match parse_cli_args(&argv) {
        Ok(a) => a,
        Err(e) => {
            eprintln!("{}", e);
            eprintln!("Run \"novidia-tui-rust --help\" for usage.");
            return 2;
        }
    };

    if args.help {
        print!("{}", format_cli_help());
        return 0;
    }
    if args.version {
        println!("{}", read_cli_version());
        return 0;
    }

    if args.update {
        let current = read_cli_version();
        let status = crate::update::check_cli_update(&current, None);
        if args.update_check {
            if let Some(error) = &status.error {
                eprintln!("Failed to check for updates: {}", error);
                return 1;
            }
            if status.update_available && status.tag.is_some() {
                println!(
                    "Update available: {} (current: v{})",
                    status.tag.as_deref().unwrap_or(""),
                    status.current
                );
                if let Some(url) = &status.url {
                    println!("Release: {}", url);
                }
            } else {
                println!("Novidia CLI is up to date (v{}).", status.current);
            }
            return 0;
        }
        if !status.update_available || status.tag.is_none() {
            if let Some(error) = &status.error {
                eprintln!("Failed to check for updates: {}", error);
                return 1;
            }
            println!("Novidia CLI is up to date (v{}).", status.current);
            return 0;
        }
        let tag = status.tag.clone().unwrap();
        let applied = crate::update::apply_cli_update(&tag, &current, None, None);
        if !applied.ok {
            eprintln!(
                "Failed to update CLI: {}",
                applied.error.as_deref().unwrap_or("unknown error")
            );
            return 1;
        }
        println!("CLI updated: v{} -> v{}", applied.from, applied.to);
        if args.update_backend {
            let options = crate::backend_client::DiscoverBackendOptions {
                backend_url: args.backend_url.clone(),
                auto_spawn: false,
                ..Default::default()
            };
            match crate::backend_client::discover_or_spawn_backend(&options) {
                Ok(discovered) => {
                    let res =
                        crate::update::apply_backend_update_via_api(&discovered.url, Some(&tag));
                    if !res.ok {
                        eprintln!(
                            "Failed to update backend: {}",
                            res.error.as_deref().unwrap_or("unknown error")
                        );
                        return 1;
                    }
                    println!(
                        "Backend updated: v{} -> v{}",
                        res.from.as_deref().unwrap_or("?"),
                        res.to.as_deref().unwrap_or("?")
                    );
                }
                Err(e) => {
                    eprintln!("{}", e);
                    return 1;
                }
            }
        }
        return 0;
    }

    let options = crate::backend_client::DiscoverBackendOptions {
        backend_url: args.backend_url.clone(),
        auto_spawn: args.auto_spawn,
        ..Default::default()
    };
    let (client, _discovered) = match NovidiaBackendClient::connect(&options) {
        Ok(v) => v,
        Err(e) => {
            eprintln!("{}", e);
            return 1;
        }
    };
    let client = Arc::new(client);

    let cwd = std::env::current_dir().unwrap_or_else(|_| Path::new(".").to_path_buf());
    let cwd_string = cwd.to_string_lossy().into_owned();
    let _ = client.register_project(&cwd_string, None);

    let approval_mode = match args.mode {
        Some(m) => {
            let _ = client.set_approval_mode(m);
            m
        }
        None => client.get_approval_mode().unwrap_or_default(),
    };

    let models = client.list_models();
    let preferences = read_workspace_preferences(&cwd_string);
    let preferred_model = args.model.clone().or_else(|| preferences.model.clone());

    let (session, _resumed) = match client.find_or_create_workspace_session(
        &cwd_string,
        args.session_id.as_deref(),
        args.resume,
        preferred_model.as_deref().or(Some("orchestrator")),
        None,
    ) {
        Ok(v) => v,
        Err(e) => {
            eprintln!("{}", e.message);
            return 1;
        }
    };

    let workspace = if session.workspace.is_empty() {
        cwd_string.clone()
    } else {
        session.workspace.clone()
    };
    let session_preferences = if workspace != cwd_string {
        read_workspace_preferences(&workspace)
    } else {
        preferences.clone()
    };
    let remembered_model = args
        .model
        .clone()
        .or_else(|| session_preferences.model.clone())
        .or_else(|| preferences.model.clone());
    let active_model = remembered_model
        .or_else(|| {
            if session.model.is_empty() {
                None
            } else {
                Some(session.model.clone())
            }
        })
        .unwrap_or_else(|| "orchestrator".to_string());

    let piped_prompt = if args.prompt.is_none() {
        read_piped_stdin()
    } else {
        None
    };
    let one_shot = args.prompt.clone().or(piped_prompt);
    if let Some(prompt) = &one_shot {
        match run_one_shot_prompt(&client, &session.id, prompt, &active_model, 120_000) {
            Ok(()) => {}
            Err(_) => return 1,
        }
        let _ = client.name_session_from_prompt(&session.summary.clone(), None);
        return 0;
    }

    let persist_workspace = workspace.clone();
    let persist_cwd = cwd_string.clone();
    let on_preferences_changed: Option<std::rc::Rc<dyn Fn(WorkspacePreferences)>> =
        Some(std::rc::Rc::new(move |prefs: WorkspacePreferences| {
            if let Err(e) = write_workspace_preferences(&persist_workspace, &prefs) {
                eprintln!("Could not save workspace preferences: {}", e);
            }
            if persist_workspace != persist_cwd {
                let _ = write_workspace_preferences(&persist_cwd, &prefs);
            }
        }));

    let mut tui = crate::app::NovidiaTui::new(crate::app::NovidiaTuiOptions {
        client: client.clone(),
        session: session.clone(),
        cwd: cwd_string.clone(),
        model: active_model,
        approval_mode,
        models,
        git_branch: None,
        plan_mode: session_preferences
            .plan_mode
            .or(preferences.plan_mode)
            .unwrap_or(false),
        goal: session_preferences
            .goal
            .clone()
            .or_else(|| preferences.goal.clone()),
        on_preferences_changed,
        read_clipboard: None,
    });

    // SIGTERM/SIGHUP -> close (equivalente ao handler do TS).
    #[cfg(unix)]
    unsafe {
        libc::signal(libc::SIGTERM, handle_term_signal as *const () as usize);
        libc::signal(libc::SIGHUP, handle_term_signal as *const () as usize);
    }
    let signal_quit_flag = tui.quit_flag();
    std::thread::spawn(move || loop {
        if SIGTERM_REQUESTED.load(Ordering::Relaxed) {
            signal_quit_flag.store(true, Ordering::Relaxed);
            break;
        }
        std::thread::sleep(Duration::from_millis(100));
    });

    tui.run();

    let (session_id, model, plan_mode, goal) = tui.resume_state();
    let prefs = WorkspacePreferences {
        model: Some(model),
        plan_mode: Some(plan_mode),
        goal,
    };
    if let Err(e) = write_workspace_preferences(&workspace, &prefs) {
        eprintln!("Could not save workspace preferences: {}", e);
    }
    if workspace != cwd_string {
        let _ = write_workspace_preferences(&cwd_string, &prefs);
    }
    if !session_id.is_empty() {
        let quoted = format!("'{}'", session_id.replace('\'', "'\\''"));
        println!("Resume this chat with novidia --session {}", quoted);
    }
    0
}
