//! Port de `pi-tui/terminal.ts`: terminal de processo com raw mode,
//! bracketed paste, negociação do protocolo Kitty e leitura de stdin em
//! thread própria alimentando o `StdinBuffer` (paridade byte a byte de teclas).

use super::keys::set_kitty_protocol_active;
use super::program_status::{
    format_program_status, is_program_status_reply, ProgramStatus, ProgramStatusState,
    PROGRAM_STATUS_QUERY,
};
use super::stdin_buffer::{StdinBuffer, StdinOutput};
use super::tui::is_da1_response;
use std::collections::VecDeque;
use std::io::{Read, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::time::Duration;

#[derive(Debug, Clone, PartialEq)]
pub enum TerminalEvent {
    Input(String),
    Resize,
}

pub trait Terminal {
    fn start(&mut self);
    fn stop(&mut self);
    fn write(&mut self, data: &str);
    fn columns(&self) -> usize;
    fn rows(&self) -> usize;
    fn poll_event(&mut self, timeout: Duration) -> Option<TerminalEvent>;
    fn drain_input(&mut self, max_ms: u64, idle_ms: u64);
    fn restore_on_exit(&mut self, before: &str, after: &str);
    fn move_by(&mut self, lines: i32);
    fn hide_cursor(&mut self);
    fn show_cursor(&mut self);
    fn clear_line(&mut self);
    fn clear_from_cursor(&mut self);
    fn clear_screen(&mut self);
    fn set_title(&mut self, title: &str);
    fn set_progress(&mut self, active: bool);
    fn set_program_status(&mut self, status: Option<&ProgramStatus>);
    fn kitty_protocol_active(&self) -> bool;
}

pub fn is_apple_terminal_session() -> bool {
    std::env::var("TERM_PROGRAM").is_ok_and(|v| v == "Apple_Terminal")
}

fn fallback_columns() -> usize {
    std::env::var("COLUMNS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(80)
}

fn fallback_rows() -> usize {
    std::env::var("LINES")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(24)
}

pub(crate) fn terminal_size() -> (usize, usize) {
    match crossterm::terminal::size() {
        Ok((c, r)) => {
            let cols = if c == 0 {
                fallback_columns()
            } else {
                c as usize
            };
            let rows = if r == 0 { fallback_rows() } else { r as usize };
            (cols, rows)
        }
        Err(_) => (fallback_columns(), fallback_rows()),
    }
}

#[derive(Default)]
struct NegotiationState {
    pending_da: i32,
    program_status_pending: bool,
    program_status_supported: bool,
    stored_statuses: Vec<String>,
    modify_other_keys: bool,
    kitty_pushed: bool,
    kitty_active: bool,
}

pub struct ProcessTerminal {
    rx: Option<mpsc::Receiver<TerminalEvent>>,
    running: Arc<AtomicBool>,
    negotiation: Arc<Mutex<NegotiationState>>,
    progress_active: Arc<AtomicBool>,
    progress_thread_spawned: bool,
    raw_enabled: bool,
}

impl Default for ProcessTerminal {
    fn default() -> Self {
        Self::new()
    }
}

impl ProcessTerminal {
    pub fn new() -> Self {
        Self {
            rx: None,
            running: Arc::new(AtomicBool::new(false)),
            negotiation: Arc::new(Mutex::new(NegotiationState::default())),
            progress_active: Arc::new(AtomicBool::new(false)),
            progress_thread_spawned: false,
            raw_enabled: false,
        }
    }

    fn write_raw(&mut self, data: &str) {
        let mut out = std::io::stdout();
        let _ = out.write_all(data.as_bytes());
        let _ = out.flush();
        if let Ok(dir) = std::env::var("PI_TUI_WRITE_LOG") {
            let path = std::path::Path::new(&dir);
            if path.is_dir() {
                let ts = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_millis())
                    .unwrap_or(0);
                let file = path.join(format!("tui-{}-{}.log", ts, std::process::id()));
                if let Ok(mut f) = std::fs::OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(file)
                {
                    let _ = f.write_all(data.as_bytes());
                }
            }
        }
    }

    fn program_status_support(&self) -> (bool, bool) {
        // (supported, should_query)
        match std::env::var("PI_PROGRAM_STATUS").as_deref() {
            Ok("1") => return (true, false),
            Ok("0") => return (false, false),
            _ => {}
        }
        if std::env::var_os("REX_SESSION").is_some() || std::env::var_os("REX_BLOCK").is_some() {
            return (true, false);
        }
        let multiplexer = std::env::var_os("TMUX").is_some()
            || std::env::var_os("STY").is_some()
            || std::env::var_os("ZELLIJ").is_some()
            || std::env::var_os("ZELLIJ_SESSION_NAME").is_some();
        if multiplexer {
            return (false, false);
        }
        (false, true)
    }
}

fn tmux_wrap(seq: &str) -> String {
    if std::env::var_os("TMUX").is_some() {
        format!("\x1bPtmux;{}\x1b\\", seq.replace('\x1b', "\x1b\x1b"))
    } else {
        seq.to_string()
    }
}

/// Filtra uma sequência de entrada pela negociação do protocolo.
/// Retorna Some(seq) se deve ser entregue como input.
fn negotiate_filter(
    state: &Arc<Mutex<NegotiationState>>,
    seq: &str,
    write_fn: &dyn Fn(&str),
) -> Option<String> {
    // Resposta de flags Kitty: \x1b[?<n>u
    if let Some(n) = parse_kitty_flags_reply(seq) {
        let mut st = state.lock().unwrap();
        if n != 0 {
            set_kitty_protocol_active(true);
            st.kitty_active = true;
            st.modify_other_keys = false;
        } else {
            st.modify_other_keys = true;
            drop(st);
            write_fn("\x1b[>4;2m");
        }
        return None;
    }
    if is_program_status_reply(seq) {
        let mut st = state.lock().unwrap();
        if st.program_status_pending {
            st.program_status_supported = true;
            st.program_status_pending = false;
            let stored = std::mem::take(&mut st.stored_statuses);
            drop(st);
            for s in stored {
                write_fn(&tmux_wrap(&s));
            }
            return None;
        }
        return Some(seq.to_string());
    }
    if is_da1_response(seq) {
        let should_enable_mok;
        {
            let mut st = state.lock().unwrap();
            if st.pending_da > 0 {
                st.pending_da -= 1;
                should_enable_mok = st.pending_da == 0 && !st.kitty_active;
                if should_enable_mok {
                    st.modify_other_keys = true;
                }
            } else {
                return Some(seq.to_string());
            }
        }
        if should_enable_mok {
            write_fn("\x1b[>4;2m");
        }
        return None;
    }
    Some(seq.to_string())
}

fn parse_kitty_flags_reply(seq: &str) -> Option<u32> {
    let body = seq.strip_prefix("\x1b[?")?.strip_suffix('u')?;
    if body.is_empty() || !body.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    body.parse().ok()
}

impl Terminal for ProcessTerminal {
    fn start(&mut self) {
        if self.rx.is_some() {
            return;
        }
        let _ = crossterm::terminal::enable_raw_mode();
        self.raw_enabled = true;
        self.write_raw("\x1b[?2004h");

        // Negociação Kitty + program status.
        let (supported, should_query) = self.program_status_support();
        let mut query = String::from("\x1b[>7u\x1b[?u");
        if should_query {
            query.push_str(PROGRAM_STATUS_QUERY);
        }
        query.push_str("\x1b[c");
        {
            let mut st = self.negotiation.lock().unwrap();
            st.pending_da = 1;
            st.program_status_supported = supported;
            st.program_status_pending = should_query;
            st.kitty_pushed = true;
        }
        self.write_raw(&query);

        let (tx, rx) = mpsc::channel::<TerminalEvent>();
        self.rx = Some(rx);
        self.running.store(true, Ordering::Relaxed);

        // Thread de leitura de stdin.
        {
            let running = self.running.clone();
            let negotiation = self.negotiation.clone();
            let tx = tx.clone();
            std::thread::spawn(move || {
                let mut buffer = StdinBuffer::new();
                let mut stdin = std::io::stdin();
                let mut chunk = [0u8; 4096];
                while running.load(Ordering::Relaxed) {
                    let readable = poll_stdin(50);
                    if readable {
                        match stdin.read(&mut chunk) {
                            Ok(0) => break,
                            Ok(n) => {
                                let outputs = buffer.process(&chunk[..n]);
                                for output in outputs {
                                    dispatch_output(&output, &negotiation, &tx);
                                }
                            }
                            Err(_) => break,
                        }
                    }
                    let flushed = buffer.check_timeout(std::time::Instant::now());
                    for output in &flushed {
                        dispatch_output(output, &negotiation, &tx);
                    }
                }
            });
        }
        // Thread de resize por polling de tamanho.
        {
            let running = self.running.clone();
            let tx = tx.clone();
            std::thread::spawn(move || {
                let mut last = terminal_size();
                while running.load(Ordering::Relaxed) {
                    std::thread::sleep(Duration::from_millis(50));
                    let now = terminal_size();
                    if now != last {
                        last = now;
                        if tx.send(TerminalEvent::Resize).is_err() {
                            break;
                        }
                    }
                }
            });
        }
    }

    fn stop(&mut self) {
        if self.progress_active.swap(false, Ordering::Relaxed) {
            self.write_raw("\x1b]9;4;0\x07");
        }
        let (supported, has_statuses, pushed, kitty_active, modify_other) = {
            let st = self.negotiation.lock().unwrap();
            (
                st.program_status_supported,
                !st.stored_statuses.is_empty(),
                st.kitty_pushed,
                st.kitty_active,
                st.modify_other_keys,
            )
        };
        if supported && has_statuses {
            if let Ok(clear) = format_program_status(&ProgramStatus::new(ProgramStatusState::Clear))
            {
                let wrapped = tmux_wrap(&clear);
                self.write_raw(&wrapped);
            }
        }
        self.write_raw("\x1b[?2004l");
        if pushed || kitty_active {
            self.write_raw("\x1b[<u");
            set_kitty_protocol_active(false);
        }
        if modify_other {
            self.write_raw("\x1b[>4;0m");
        }
        self.running.store(false, Ordering::Relaxed);
        if self.raw_enabled {
            let _ = crossterm::terminal::disable_raw_mode();
            self.raw_enabled = false;
        }
        self.rx = None;
    }

    fn write(&mut self, data: &str) {
        self.write_raw(data);
    }

    fn columns(&self) -> usize {
        terminal_size().0
    }

    fn rows(&self) -> usize {
        terminal_size().1
    }

    fn poll_event(&mut self, timeout: Duration) -> Option<TerminalEvent> {
        let rx = self.rx.as_ref()?;
        rx.recv_timeout(timeout).ok()
    }

    fn drain_input(&mut self, max_ms: u64, idle_ms: u64) {
        let (pushed, kitty_active, modify_other) = {
            let st = self.negotiation.lock().unwrap();
            (st.kitty_pushed, st.kitty_active, st.modify_other_keys)
        };
        if pushed || kitty_active {
            self.write_raw("\x1b[<u");
        }
        if modify_other {
            self.write_raw("\x1b[>4;0m");
        }
        let Some(rx) = &self.rx else { return };
        let start = std::time::Instant::now();
        let max_dur = Duration::from_millis(max_ms);
        loop {
            let elapsed = start.elapsed();
            if elapsed >= max_dur {
                break;
            }
            let wait = Duration::from_millis(idle_ms).min(max_dur - elapsed);
            match rx.recv_timeout(wait) {
                Ok(_) => continue,
                Err(_) => break,
            }
        }
    }

    fn restore_on_exit(&mut self, before: &str, after: &str) {
        let mut out = String::from(before);
        if self.progress_active.load(Ordering::Relaxed) {
            out.push_str("\x1b]9;4;0\x07");
        }
        let (supported, has_statuses, pushed, kitty_active, modify_other) = {
            let st = self.negotiation.lock().unwrap();
            (
                st.program_status_supported,
                !st.stored_statuses.is_empty(),
                st.kitty_pushed,
                st.kitty_active,
                st.modify_other_keys,
            )
        };
        if supported && has_statuses {
            if let Ok(clear) = format_program_status(&ProgramStatus::new(ProgramStatusState::Clear))
            {
                out.push_str(&tmux_wrap(&clear));
            }
        }
        out.push_str("\x1b[?2004l");
        if pushed || kitty_active {
            out.push_str("\x1b[<u");
        }
        if modify_other {
            out.push_str("\x1b[>4;0m");
        }
        out.push_str(after);
        let mut stdout = std::io::stdout();
        let _ = stdout.write_all(out.as_bytes());
        let _ = stdout.flush();
    }

    fn move_by(&mut self, lines: i32) {
        if lines > 0 {
            self.write_raw(&format!("\x1b[{}B", lines));
        } else if lines < 0 {
            self.write_raw(&format!("\x1b[{}A", -lines));
        }
    }

    fn hide_cursor(&mut self) {
        self.write_raw("\x1b[?25l");
    }

    fn show_cursor(&mut self) {
        self.write_raw("\x1b[?25h");
    }

    fn clear_line(&mut self) {
        self.write_raw("\x1b[K");
    }

    fn clear_from_cursor(&mut self) {
        self.write_raw("\x1b[J");
    }

    fn clear_screen(&mut self) {
        self.write_raw("\x1b[2J\x1b[H");
    }

    fn set_title(&mut self, title: &str) {
        let sanitized: String = title
            .chars()
            .filter(|c| {
                let cp = *c as u32;
                !(cp < 0x20 || (0x7f..=0x9f).contains(&cp))
            })
            .collect();
        self.write_raw(&format!("\x1b]0;{}\x07", sanitized));
    }

    fn set_progress(&mut self, active: bool) {
        self.progress_active.store(active, Ordering::Relaxed);
        if active {
            self.write_raw("\x1b]9;4;3\x07");
            if !self.progress_thread_spawned {
                self.progress_thread_spawned = true;
                let flag = self.progress_active.clone();
                std::thread::spawn(move || {
                    while flag.load(Ordering::Relaxed) {
                        std::thread::sleep(Duration::from_millis(1000));
                        if flag.load(Ordering::Relaxed) {
                            let mut out = std::io::stdout();
                            let _ = out.write_all(b"\x1b]9;4;3\x07");
                            let _ = out.flush();
                        }
                    }
                });
            }
        } else {
            self.write_raw("\x1b]9;4;0\x07");
        }
    }

    fn set_program_status(&mut self, status: Option<&ProgramStatus>) {
        let seq = match status {
            Some(s) => match format_program_status(s) {
                Ok(seq) => seq,
                Err(_) => return,
            },
            None => match format_program_status(&ProgramStatus::new(ProgramStatusState::Clear)) {
                Ok(seq) => seq,
                Err(_) => return,
            },
        };
        let supported = self.negotiation.lock().unwrap().program_status_supported;
        if supported {
            let wrapped = tmux_wrap(&seq);
            self.write_raw(&wrapped);
        } else {
            self.negotiation.lock().unwrap().stored_statuses.push(seq);
        }
    }

    fn kitty_protocol_active(&self) -> bool {
        self.negotiation.lock().unwrap().kitty_active
    }
}

fn dispatch_output(
    output: &StdinOutput,
    negotiation: &Arc<Mutex<NegotiationState>>,
    tx: &mpsc::Sender<TerminalEvent>,
) {
    // Escritas de negociação a partir da thread de leitura usam um handle
    // stdout próprio (equivalente ao write do TS).
    let write_fn = |data: &str| {
        let mut out = std::io::stdout();
        let _ = out.write_all(data.as_bytes());
        let _ = out.flush();
    };
    match output {
        StdinOutput::Paste(content) => {
            let rewrapped = format!("\x1b[200~{}\x1b[201~", content);
            let _ = tx.send(TerminalEvent::Input(rewrapped));
        }
        StdinOutput::Data(seq) => {
            if let Some(forwarded) = negotiate_filter(negotiation, seq, &write_fn) {
                let _ = tx.send(TerminalEvent::Input(forwarded));
            }
        }
    }
}

#[cfg(unix)]
fn poll_stdin(timeout_ms: i32) -> bool {
    let mut pfd = libc::pollfd {
        fd: libc::STDIN_FILENO,
        events: libc::POLLIN,
        revents: 0,
    };
    let rc = unsafe { libc::poll(&mut pfd, 1, timeout_ms) };
    rc > 0 && (pfd.revents & libc::POLLIN) != 0
}

#[cfg(not(unix))]
fn poll_stdin(_timeout_ms: i32) -> bool {
    true
}

// ---------------------------------------------------------------------------
// MockTerminal para testes
// ---------------------------------------------------------------------------

pub struct MockTerminal {
    pub events: VecDeque<TerminalEvent>,
    pub output: std::rc::Rc<std::cell::RefCell<Vec<String>>>,
    pub columns_value: usize,
    pub rows_value: usize,
    pub kitty: bool,
    pub started: bool,
    pub stopped: bool,
}

impl MockTerminal {
    pub fn new(columns: usize, rows: usize) -> Self {
        Self {
            events: VecDeque::new(),
            output: std::rc::Rc::new(std::cell::RefCell::new(Vec::new())),
            columns_value: columns,
            rows_value: rows,
            kitty: false,
            started: false,
            stopped: false,
        }
    }

    pub fn push_input(&mut self, data: &str) {
        self.events
            .push_back(TerminalEvent::Input(data.to_string()));
    }

    pub fn push_resize(&mut self) {
        self.events.push_back(TerminalEvent::Resize);
    }

    pub fn all_output(&self) -> String {
        self.output.borrow().concat()
    }

    pub fn output_handle(&self) -> std::rc::Rc<std::cell::RefCell<Vec<String>>> {
        self.output.clone()
    }
}

impl Terminal for MockTerminal {
    fn start(&mut self) {
        self.started = true;
    }
    fn stop(&mut self) {
        self.stopped = true;
    }
    fn write(&mut self, data: &str) {
        self.output.borrow_mut().push(data.to_string());
    }
    fn columns(&self) -> usize {
        self.columns_value
    }
    fn rows(&self) -> usize {
        self.rows_value
    }
    fn poll_event(&mut self, _timeout: Duration) -> Option<TerminalEvent> {
        self.events.pop_front()
    }
    fn drain_input(&mut self, _max_ms: u64, _idle_ms: u64) {
        self.events.clear();
    }
    fn restore_on_exit(&mut self, before: &str, after: &str) {
        self.output
            .borrow_mut()
            .push(format!("{}{}", before, after));
    }
    fn move_by(&mut self, lines: i32) {
        if lines > 0 {
            self.write(&format!("\x1b[{}B", lines));
        } else if lines < 0 {
            self.write(&format!("\x1b[{}A", -lines));
        }
    }
    fn hide_cursor(&mut self) {
        self.write("\x1b[?25l");
    }
    fn show_cursor(&mut self) {
        self.write("\x1b[?25h");
    }
    fn clear_line(&mut self) {
        self.write("\x1b[K");
    }
    fn clear_from_cursor(&mut self) {
        self.write("\x1b[J");
    }
    fn clear_screen(&mut self) {
        self.write("\x1b[2J\x1b[H");
    }
    fn set_title(&mut self, title: &str) {
        self.write(&format!("\x1b]0;{}\x07", title));
    }
    fn set_progress(&mut self, active: bool) {
        self.write(if active {
            "\x1b]9;4;3\x07"
        } else {
            "\x1b]9;4;0\x07"
        });
    }
    fn set_program_status(&mut self, status: Option<&ProgramStatus>) {
        if let Some(s) = status {
            if let Ok(seq) = format_program_status(s) {
                self.write(&seq);
            }
        }
    }
    fn kitty_protocol_active(&self) -> bool {
        self.kitty
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mock_records_and_queries() {
        let mut term = MockTerminal::new(80, 24);
        term.start();
        term.write("hello");
        term.hide_cursor();
        assert_eq!(term.all_output(), "hello\x1b[?25l");
        term.push_input("a");
        assert_eq!(
            term.poll_event(Duration::from_millis(1)),
            Some(TerminalEvent::Input("a".into()))
        );
        assert_eq!(term.columns(), 80);
    }

    #[test]
    fn kitty_flags_parse() {
        assert_eq!(parse_kitty_flags_reply("\x1b[?7u"), Some(7));
        assert_eq!(parse_kitty_flags_reply("\x1b[?0u"), Some(0));
        assert_eq!(parse_kitty_flags_reply("\x1b[c"), None);
    }
}
