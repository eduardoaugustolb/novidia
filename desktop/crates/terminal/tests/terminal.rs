//! Integration tests that drive real child processes.
//!
//! The PTY tests require a Linux host with `/dev/ptmx`; they are skipped
//! automatically when the environment has no pseudo terminal support.

use std::time::Duration;

use novidia_terminal::{BackendPreference, SessionStatus, TerminalConfig, TerminalSession};

fn shell_available() -> bool {
    std::path::Path::new("/bin/sh").exists()
}

fn pty_available() -> bool {
    std::path::Path::new("/dev/ptmx").exists()
}

/// Collects the output of a session until the child exits.
async fn drain(session: &TerminalSession) -> String {
    let mut text = String::new();
    while let Some(chunk) = session.read().await {
        text.push_str(&chunk.text);
    }
    text
}

#[tokio::test]
async fn pty_runs_shell_and_reports_output_and_exit_code() {
    if !shell_available() || !pty_available() {
        eprintln!("skipping: no shell or no pty available");
        return;
    }

    let config = TerminalConfig::new("/bin/sh")
        .arg("-c")
        .arg("echo hello")
        .backend(BackendPreference::Pty);
    let session = TerminalSession::spawn(config)
        .await
        .expect("spawn pty session");

    let status = session.wait_exit().await.expect("exit status");
    assert_eq!(status.code, Some(0), "unexpected exit status");
    assert!(status.success());
    assert!(status.signal.is_none());

    let output = drain(&session).await;
    assert!(
        output.contains("hello"),
        "expected hello in output, got {output:?}"
    );
}

#[tokio::test]
async fn pty_reports_a_non_zero_exit_code() {
    if !shell_available() || !pty_available() {
        eprintln!("skipping: no shell or no pty available");
        return;
    }

    let config = TerminalConfig::new("/bin/sh")
        .arg("-c")
        .arg("exit 3")
        .backend(BackendPreference::Pty);
    let session = TerminalSession::spawn(config)
        .await
        .expect("spawn pty session");

    let status = session.wait_exit().await.expect("exit status");
    assert_eq!(status.code, Some(3));
    assert!(!status.success());
}

#[tokio::test]
async fn pty_accepts_stdin_and_echoes_it_back() {
    if !shell_available() || !pty_available() {
        eprintln!("skipping: no shell or no pty available");
        return;
    }

    let config = TerminalConfig::new("/bin/sh")
        .arg("-c")
        .arg("read line; echo got:$line")
        .backend(BackendPreference::Pty);
    let session = TerminalSession::spawn(config)
        .await
        .expect("spawn pty session");

    session.write_line("value").await.expect("write stdin");

    let status = session.wait_exit().await.expect("exit status");
    assert_eq!(status.code, Some(0));

    let output = drain(&session).await;
    assert!(
        output.contains("got:value"),
        "expected echoed value, got {output:?}"
    );
}

#[tokio::test]
async fn pty_forwards_the_working_directory_and_environment() {
    if !shell_available() || !pty_available() {
        eprintln!("skipping: no shell or no pty available");
        return;
    }

    let config = TerminalConfig::new("/bin/sh")
        .arg("-c")
        .arg("echo $NOVIDIA_MARKER; pwd")
        .cwd("/tmp")
        .env("NOVIDIA_MARKER", "present")
        .backend(BackendPreference::Pty);
    let session = TerminalSession::spawn(config)
        .await
        .expect("spawn pty session");

    let status = session.wait_exit().await.expect("exit status");
    assert_eq!(status.code, Some(0));

    let output = drain(&session).await;
    assert!(output.contains("present"), "got {output:?}");
    assert!(output.contains("/tmp"), "got {output:?}");
}

#[tokio::test]
async fn pipe_backend_runs_a_process_without_a_pty() {
    if !shell_available() {
        eprintln!("skipping: no shell available");
        return;
    }

    let config = TerminalConfig::new("/bin/sh")
        .arg("-c")
        .arg("echo hello")
        .backend(BackendPreference::Pipe);
    let session = TerminalSession::spawn(config)
        .await
        .expect("spawn pipe session");

    assert_eq!(session.backend_name(), "pipe");
    let status = session.wait_exit().await.expect("exit status");
    assert_eq!(status.code, Some(0));

    let output = drain(&session).await;
    assert!(output.contains("hello"), "got {output:?}");
}

#[tokio::test]
async fn pipe_backend_reports_signals_and_exit_status() {
    if !shell_available() {
        eprintln!("skipping: no shell available");
        return;
    }

    let config = TerminalConfig::new("/bin/sh")
        .arg("-c")
        .arg("kill -TERM $$")
        .backend(BackendPreference::Pipe);
    let session = TerminalSession::spawn(config)
        .await
        .expect("spawn pipe session");

    let status = session.wait_exit().await.expect("exit status");
    assert_eq!(status.signal, Some(libc::SIGTERM));
    assert!(status.code.is_none());
}

#[tokio::test]
async fn session_status_transitions_to_exited() {
    if !shell_available() {
        eprintln!("skipping: no shell available");
        return;
    }

    let config = TerminalConfig::new("/bin/sh")
        .arg("-c")
        .arg("exit 0")
        .backend(BackendPreference::Pipe);
    let session = TerminalSession::spawn(config)
        .await
        .expect("spawn pipe session");

    assert_eq!(session.status(), SessionStatus::Running);
    let status = session.wait_exit().await.expect("exit status");
    assert_eq!(status.code, Some(0));
    assert!(matches!(session.status(), SessionStatus::Exited(_)));
}

#[tokio::test]
async fn terminate_kills_a_long_running_child() {
    if !shell_available() {
        eprintln!("skipping: no shell available");
        return;
    }

    let config = TerminalConfig::new("/bin/sh")
        .arg("-c")
        .arg("sleep 30")
        .backend(BackendPreference::Pipe)
        .terminate_grace(Duration::from_millis(200));
    let session = TerminalSession::spawn(config)
        .await
        .expect("spawn pipe session");

    session.terminate().await.expect("terminate");
    let status = session.status();
    assert!(matches!(status, SessionStatus::Exited(_)));
}

#[tokio::test]
async fn resize_updates_the_parsed_screen() {
    if !shell_available() || !pty_available() {
        eprintln!("skipping: no shell or no pty available");
        return;
    }

    let config = TerminalConfig::new("/bin/sh")
        .arg("-c")
        .arg("echo resized")
        .size(24, 80)
        .backend(BackendPreference::Pty);
    let session = TerminalSession::spawn(config)
        .await
        .expect("spawn pty session");

    session.resize(10, 40).expect("resize");
    let _ = session.wait_exit().await.expect("exit status");
    let _ = drain(&session).await;

    let screen = session.screen();
    assert_eq!(screen.len(), 10, "screen should have ten rows");
    assert!(
        screen.iter().any(|line| line.contains("resized")),
        "screen should contain the output, got {screen:?}"
    );
}

#[tokio::test]
async fn pty_child_really_runs_on_a_tty() {
    if !shell_available() || !pty_available() {
        eprintln!("skipping: no shell or no pty available");
        return;
    }

    let config = TerminalConfig::new("/bin/sh")
        .arg("-c")
        .arg("if [ -t 0 ] && [ -t 1 ]; then echo IS_TTY; else echo NOT_TTY; fi")
        .backend(BackendPreference::Pty);
    let session = TerminalSession::spawn(config)
        .await
        .expect("spawn pty session");

    let status = session.wait_exit().await.expect("exit status");
    assert_eq!(status.code, Some(0));

    let output = drain(&session).await;
    assert!(
        output.contains("IS_TTY"),
        "the child must be attached to a tty, got {output:?}"
    );
}

#[tokio::test]
async fn pty_resize_is_visible_to_the_child() {
    if !shell_available() || !pty_available() {
        eprintln!("skipping: no shell or no pty available");
        return;
    }

    let config = TerminalConfig::new("/bin/sh")
        .arg("-c")
        .arg("sleep 0.2; stty size")
        .size(24, 80)
        .backend(BackendPreference::Pty);
    let session = TerminalSession::spawn(config)
        .await
        .expect("spawn pty session");

    session.resize(30, 100).expect("resize");

    let status = session.wait_exit().await.expect("exit status");
    assert_eq!(status.code, Some(0));

    let output = drain(&session).await;
    assert!(
        output.contains("30 100"),
        "the child must observe the new window size, got {output:?}"
    );
}

#[tokio::test]
async fn scrollback_keeps_lines_that_scrolled_away() {
    if !shell_available() || !pty_available() {
        eprintln!("skipping: no shell or no pty available");
        return;
    }

    let config = TerminalConfig::new("/bin/sh")
        .arg("-c")
        .arg("for i in 1 2 3 4 5 6 7 8; do echo line$i; done")
        .size(3, 40)
        .backend(BackendPreference::Pty);
    let session = TerminalSession::spawn(config)
        .await
        .expect("spawn pty session");

    let _ = session.wait_exit().await.expect("exit status");
    let _ = drain(&session).await;

    let scrollback = session.scrollback_text();
    assert!(
        scrollback.contains("line1"),
        "scrollback should keep old lines, got {scrollback:?}"
    );
}

#[test]
fn parser_handles_del_charset_editing_alt_screen_and_revision() {
    use novidia_terminal::TerminalParser;

    let mut parser = TerminalParser::new(4, 20, 100, 1024 * 1024);
    let r0 = parser.revision();
    assert_eq!(r0, 0);

    // 0x7f (DEL) must not print to the grid or returned text.
    let out = parser.feed(b"ab\x7fcd");
    assert_eq!(out, "abcd");
    assert_eq!(parser.screen_lines()[0], "abcd");
    assert!(parser.revision() > r0);

    // Multi-byte charset designation ESC ( B / ESC ) 0 must not leak 'B' or '0'.
    let out = parser.feed(b"\x1b(B\x1b)0\x1b*B\x1b+B!");
    assert_eq!(out, "!");
    assert_eq!(parser.screen_lines()[0], "abcd!");

    // CSI P (DCH delete chars), CSI @ (ICH insert chars), CSI X (ECH erase chars).
    let mut edit = TerminalParser::new(4, 20, 100, 1024 * 1024);
    edit.feed(b"abcdef");
    edit.feed(b"\x1b[1;2H\x1b[2P"); // delete 'b','c' at col 1 -> "adef"
    assert_eq!(edit.screen_lines()[0], "adef");
    edit.feed(b"\x1b[1;2H\x1b[2@"); // insert 2 spaces at col 1 -> "a  def"
    assert_eq!(edit.screen_lines()[0], "a  def");
    edit.feed(b"\x1b[1;4H\x1b[2X"); // erase 2 chars at col 3 -> "a    f"
    assert_eq!(edit.screen_lines()[0], "a    f");

    // DEC private modes: ?1049h/l, ?2004h/l, ?25h/l.
    let mut dec = TerminalParser::new(3, 20, 100, 1024 * 1024);
    dec.feed(b"main1\nmain2\nmain3\nmain4");
    assert_eq!(dec.scrollback_lines(), vec!["main1".to_owned()]);
    assert_eq!(dec.visible_window(1).len(), 4);
    let before_alt = dec.cursor_position();

    dec.feed(b"\x1b[?1049h\x1b[?25l\x1b[?2004h");
    assert!(dec.is_alt_screen());
    assert!(!dec.cursor_visible());
    assert!(dec.bracketed_paste());
    assert_eq!(dec.cursor_position(), (0, 0));
    dec.feed(b"alt-ui\nline2\nline3\nline4");
    // Alt screen scrolling must not pollute primary scrollback.
    assert_eq!(dec.scrollback_lines(), vec!["main1".to_owned()]);

    let rev_before_leave = dec.revision();
    dec.feed(b"\x1b[?1049l\x1b[?25h\x1b[?2004l");
    assert!(!dec.is_alt_screen());
    assert!(dec.cursor_visible());
    assert!(!dec.bracketed_paste());
    assert_eq!(dec.cursor_position(), before_alt);
    assert_eq!(dec.screen_lines()[0], "main2");
    assert!(dec.revision() > rev_before_leave);

    // visible_window limits scrollback cloned.
    let mut scrolled = TerminalParser::new(2, 20, 100, 1024 * 1024);
    scrolled.feed(b"l1\nl2\nl3\nl4\nl5");
    let win = scrolled.visible_window(1);
    assert_eq!(win, vec!["l3".to_owned(), "l4".to_owned(), "l5".to_owned()]);
}

#[tokio::test]
async fn pty_sets_xterm_256color_and_truecolor_by_default() {
    if !shell_available() || !pty_available() {
        eprintln!("skipping: no shell or no pty available");
        return;
    }

    let config = TerminalConfig::new("/bin/sh")
        .arg("-c")
        .arg("echo TERM=$TERM; echo COLORTERM=$COLORTERM")
        .backend(BackendPreference::Pty);
    let session = TerminalSession::spawn(config)
        .await
        .expect("spawn pty session");

    let status = session.wait_exit().await.expect("exit status");
    assert!(status.success());
    let output = drain(&session).await;
    assert!(output.contains("TERM=xterm-256color"), "got {output:?}");
    assert!(output.contains("COLORTERM=truecolor"), "got {output:?}");
}
