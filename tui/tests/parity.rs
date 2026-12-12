//! Testes de paridade comportamental Rust × TS (telas e comandos principais).

use novidia_tui::backend_client::ApprovalMode;
use novidia_tui::cli::{format_cli_help, parse_cli_args, read_cli_version};
use novidia_tui::commands::{format_help_text, parse_slash_command};
use novidia_tui::home::{
    render_composer_hints, render_home_screen, ComposerHintsOptions, HomeScreenState,
};
use novidia_tui::pi_tui::components::editor::{Editor, EditorOptions, EditorTheme};
use novidia_tui::pi_tui::keybindings::KeybindingsManager;
use novidia_tui::pi_tui::tui::{Component, InputContext};
use std::cell::RefCell;
use std::rc::Rc;

fn test_ctx() -> InputContext {
    InputContext {
        kb: Rc::new(KeybindingsManager::new()),
        request_render: Rc::new(|_| {}),
    }
}

fn test_editor(borderless: bool) -> Editor {
    novidia_tui::pi_tui::keys::set_kitty_protocol_active(false);
    Editor::new(
        EditorTheme::default(),
        EditorOptions {
            borderless,
            placeholder: "Ask anything — / comandos · @ arquivos".to_string(),
            ..Default::default()
        },
    )
}

#[test]
fn home_screen_matches_ts_layout() {
    let state = HomeScreenState {
        cwd: "/home/u/proj".into(),
        git_branch: Some("main".into()),
        session_id: "s1".into(),
        model: "z-ai/glm-5.3-flash".into(),
        approval_mode: ApprovalMode::Yolo,
        backend_url: "http://127.0.0.1:8788".into(),
    };
    let lines = render_home_screen(&state, 100, 30, false, None);
    assert_eq!(lines[0], "");
    assert!(lines[1].contains("⠰⣶⣤⣤⣀⣀⡀"), "{lines:?}");
    assert!(lines.iter().any(|l| l.contains("Novidia")));
    assert!(lines
        .iter()
        .any(|l| l.contains("A pocketknife for local AI.")));
    assert!(lines
        .iter()
        .any(|l| l.contains("What should we build today?")));
    assert!(lines.iter().any(|l| l.contains("/proj (main)")));
    assert!(lines.iter().any(|l| l.contains("GLM")));
    assert!(lines.iter().any(|l| l.contains("YOLO")));
    assert!(lines.iter().any(|l| l.contains("/help commands")));
    assert_eq!(lines.last().unwrap(), "");
    // reveal parcial: linhas além do reveal ficam vazias
    let partial = render_home_screen(&state, 100, 30, false, Some(2));
    assert!(partial[1].contains("⠰"));
    assert_eq!(partial[3], "");
}

#[test]
fn composer_hints_match_ts_strings() {
    let hints = render_composer_hints(&ComposerHintsOptions {
        model: "orchestrator".into(),
        approval_mode: ApprovalMode::Normal,
        running: false,
        resumable: false,
        image_count: 0,
        width: 60,
        color: false,
    });
    assert!(hints.starts_with("Orchestrator  ·  Normal"));
    assert!(hints.ends_with("⏎ enviar  ·  ⇧⏎ nova linha"));
    assert_eq!(hints.chars().count(), 60);
    let running = render_composer_hints(&ComposerHintsOptions {
        model: "glm".into(),
        approval_mode: ApprovalMode::Normal,
        running: true,
        resumable: false,
        image_count: 2,
        width: 60,
        color: false,
    });
    assert!(running.starts_with("2 PNG · Esc remover"), "{running:?}");
    assert!(running.contains("Esc cancela"));
}

#[test]
fn editor_typing_submit_and_borders() {
    let mut editor = test_editor(false);
    let submitted: Rc<RefCell<Option<String>>> = Rc::new(RefCell::new(None));
    let cloned = submitted.clone();
    editor.on_submit = Some(Rc::new(move |t| *cloned.borrow_mut() = Some(t)));
    let ctx = test_ctx();
    for ch in "hello".chars() {
        editor.handle_input(&ch.to_string(), &ctx);
    }
    assert_eq!(editor.get_text(), "hello");
    let lines = editor.render(20);
    assert!(lines[0].starts_with('─'), "{lines:?}");
    assert!(lines.iter().any(|l| l.contains("hello")), "{lines:?}");
    editor.handle_input("\r", &ctx);
    assert_eq!(submitted.borrow().as_deref(), Some("hello"));
    assert_eq!(editor.get_text(), "");
}

#[test]
fn editor_newline_ctrlj_and_kill_yank() {
    let mut editor = test_editor(true);
    let ctx = test_ctx();
    for ch in "ab".chars() {
        editor.handle_input(&ch.to_string(), &ctx);
    }
    editor.handle_input("\n", &ctx); // bare \n = nova linha no editor
    for ch in "cd".chars() {
        editor.handle_input(&ch.to_string(), &ctx);
    }
    assert_eq!(editor.get_text(), "ab\ncd");
    editor.handle_input("\x01", &ctx); // ctrl+a início da linha
    editor.handle_input("\x0b", &ctx); // ctrl+k mata até o fim da linha
    assert_eq!(editor.get_text(), "ab\n");
    editor.handle_input("\x19", &ctx); // ctrl+y cola "cd"
    assert_eq!(editor.get_text(), "ab\ncd");
}

#[test]
fn cli_parse_help_and_version() {
    let args = parse_cli_args(&[
        "--model".into(),
        "glm".into(),
        "--mode".into(),
        "yolo".into(),
    ])
    .unwrap();
    assert_eq!(args.model.as_deref(), Some("z-ai/glm-5.3-flash"));
    assert_eq!(args.mode, Some(ApprovalMode::Yolo));
    assert!(parse_cli_args(&["--bogus".into()]).is_err());
    let help = format_cli_help();
    assert!(help.contains("Interactive Keys:"));
    assert!(help.contains("/new, /sessions, /model"));
    assert_eq!(read_cli_version(), env!("CARGO_PKG_VERSION"));
    let parsed = parse_slash_command("/MODEL glm").unwrap();
    assert_eq!(parsed.name, "model");
    assert!(format_help_text().contains("Keyboard Shortcuts:"));
}

#[test]
fn binary_help_and_version_smoke() {
    let bin = env!("CARGO_BIN_EXE_novidia-tui");
    let help = std::process::Command::new(bin)
        .arg("--help")
        .output()
        .unwrap();
    assert!(help.status.success());
    let text = String::from_utf8_lossy(&help.stdout);
    assert!(text.contains("Novidia Interactive CLI"), "{text:?}");
    let version = std::process::Command::new(bin)
        .arg("--version")
        .output()
        .unwrap();
    assert!(version.status.success());
    assert_eq!(
        String::from_utf8_lossy(&version.stdout).trim(),
        env!("CARGO_PKG_VERSION")
    );
}
