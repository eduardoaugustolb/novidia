//! High level asynchronous terminal session.
//!
//! [`TerminalSession`] owns one child process, a background reader that feeds
//! the ANSI parser and the exit notification of the child. It offers the
//! operations the native application needs: writing stdin bytes, resizing the
//! terminal, awaiting the exit status, reading buffered output and inspecting
//! the rendered screen and scrollback.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio::sync::{Mutex as AsyncMutex, mpsc, watch};

use crate::backend::{ExitStatus, TerminalBackend, TerminalProcess, TerminalSignal};
use crate::config::{BackendPreference, SpawnSpec, TerminalConfig, TerminalOwner};
use crate::error::{Result, TerminalError};
use crate::parser::TerminalParser;
use crate::pipe::PipeBackend;
use crate::pty::PtyBackend;

/// One chunk of output produced by the child process.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TerminalOutput {
    /// Raw bytes read from the terminal.
    pub bytes: Vec<u8>,
    /// Printable text extracted from `bytes`, with escape sequences removed.
    pub text: String,
}

/// Lifecycle state of a terminal session.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionStatus {
    /// The child is still running.
    Running,
    /// The child exited with the given status.
    Exited(ExitStatus),
}

/// A live terminal session.
///
/// The session is `Send + Sync` and can be shared between tasks.
pub struct TerminalSession {
    process: Arc<dyn TerminalProcess>,
    output: AsyncMutex<mpsc::Receiver<TerminalOutput>>,
    parser: Arc<Mutex<TerminalParser>>,
    exit: watch::Receiver<Option<ExitStatus>>,
    terminate_grace: Duration,
    owner: TerminalOwner,
}

impl std::fmt::Debug for TerminalSession {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("TerminalSession")
            .field("backend", &self.process.backend_name())
            .field("pid", &self.process.pid())
            .finish()
    }
}

impl TerminalSession {
    /// Spawns a session using the backend requested by `config`.
    ///
    /// With [`BackendPreference::Auto`] the PTY backend is preferred and the
    /// pipe backend is used as fallback, so the same code works in
    /// environments without `/dev/ptmx`.
    pub async fn spawn(config: TerminalConfig) -> Result<Self> {
        let spec = config.validate()?;
        let terminate_grace = config.terminate_grace;
        let process = spawn_process(&spec, config.backend).await?;
        Self::from_process(process, &config, terminate_grace)
    }

    /// Spawns a session with an explicit backend, ignoring the preference of
    /// the configuration.
    pub async fn spawn_with(
        config: TerminalConfig,
        backend: impl TerminalBackend + 'static,
    ) -> Result<Self> {
        let spec = config.validate()?;
        let terminate_grace = config.terminate_grace;
        let process = backend.spawn(&spec).await?;
        Self::from_process(process, &config, terminate_grace)
    }

    fn from_process(
        process: Box<dyn TerminalProcess>,
        config: &TerminalConfig,
        terminate_grace: Duration,
    ) -> Result<Self> {
        let process: Arc<dyn TerminalProcess> = Arc::from(process);
        let reader = process.take_reader()?;
        let exit = process.subscribe_exit();

        let (sender, receiver) = mpsc::channel::<TerminalOutput>(256);
        let parser = Arc::new(Mutex::new(TerminalParser::new(
            config.rows,
            config.cols,
            config.scrollback_lines,
            config.scrollback_max_bytes,
        )));
        let parser_task = Arc::clone(&parser);
        tokio::spawn(async move {
            let mut reader = reader;
            let mut buffer = vec![0_u8; 8192];
            loop {
                let read = match read_chunk(&mut reader, &mut buffer).await {
                    Ok(0) => break,
                    Ok(read) => read,
                    Err(_) => break,
                };
                let bytes = buffer[..read].to_vec();
                let text = {
                    let mut guard = match parser_task.lock() {
                        Ok(guard) => guard,
                        Err(poisoned) => poisoned.into_inner(),
                    };
                    guard.feed(&bytes)
                };
                if sender.send(TerminalOutput { bytes, text }).await.is_err() {
                    break;
                }
            }
        });

        Ok(TerminalSession {
            process,
            output: AsyncMutex::new(receiver),
            parser,
            exit,
            terminate_grace,
            owner: config.owner,
        })
    }

    /// Owner of this terminal session (`user` or `agent`).
    pub fn owner(&self) -> TerminalOwner {
        self.owner
    }

    /// Identifier of the backend that runs this session.
    pub fn backend_name(&self) -> &'static str {
        self.process.backend_name()
    }

    /// Process id of the child, when the backend has one.
    pub fn pid(&self) -> Option<i32> {
        self.process.pid()
    }

    /// Writes bytes to the terminal input.
    pub async fn write(&self, data: &[u8]) -> Result<()> {
        self.process.write(data).await
    }

    /// Writes UTF-8 text to the terminal input.
    pub async fn write_str(&self, text: &str) -> Result<()> {
        self.process.write(text.as_bytes()).await
    }

    /// Writes UTF-8 text followed by a newline to the terminal input.
    pub async fn write_line(&self, text: &str) -> Result<()> {
        let mut payload = text.as_bytes().to_vec();
        payload.push(b'\n');
        self.process.write(&payload).await
    }

    /// Resizes the terminal window and keeps the parser in sync.
    pub fn resize(&self, rows: u16, cols: u16) -> Result<()> {
        self.process.resize(rows, cols)?;
        let mut guard = match self.parser.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        };
        guard.resize(rows, cols);
        Ok(())
    }

    /// Closes the input side of the terminal.
    pub async fn close_stdin(&self) -> Result<()> {
        self.process.close_stdin().await
    }

    /// Delivers a signal to the terminal process group.
    pub fn signal(&self, signal: TerminalSignal) -> Result<()> {
        self.process.signal(signal)
    }

    /// Awaits the next chunk of output.
    ///
    /// Returns `None` when the child closed its output and the buffer is
    /// drained.
    pub async fn read(&self) -> Option<TerminalOutput> {
        let mut receiver = self.output.lock().await;
        receiver.recv().await
    }

    /// Returns the next buffered chunk without waiting.
    pub fn try_read(&self) -> Option<TerminalOutput> {
        let mut receiver = match self.output.try_lock() {
            Ok(guard) => guard,
            Err(_) => return None,
        };
        receiver.try_recv().ok()
    }

    /// Current lifecycle status of the session.
    pub fn status(&self) -> SessionStatus {
        match *self.exit.borrow() {
            Some(status) => SessionStatus::Exited(status),
            None => SessionStatus::Running,
        }
    }

    /// Awaits the exit status of the child.
    pub async fn wait_exit(&self) -> Result<ExitStatus> {
        let mut receiver = self.exit.clone();
        loop {
            if let Some(status) = *receiver.borrow_and_update() {
                return Ok(status);
            }
            if receiver.changed().await.is_err() {
                return Err(TerminalError::Closed);
            }
        }
    }

    /// Sends `SIGTERM`, then escalates to `SIGKILL` after the grace period.
    pub async fn terminate(&self) -> Result<()> {
        self.signal(TerminalSignal::SIGTERM)?;
        let grace = self.terminate_grace;
        match tokio::time::timeout(grace, self.wait_exit()).await {
            Ok(result) => {
                result?;
                Ok(())
            }
            Err(_) => {
                self.signal(TerminalSignal::SIGKILL)?;
                self.wait_exit().await?;
                Ok(())
            }
        }
    }

    /// Sends `SIGKILL` to the terminal process group.
    pub async fn kill(&self) -> Result<()> {
        self.signal(TerminalSignal::SIGKILL)?;
        self.wait_exit().await?;
        Ok(())
    }

    /// Terminates the session and waits until the child is reaped.
    pub async fn close(&self) -> Result<()> {
        self.terminate().await
    }

    /// The rendered screen, one entry per row.
    pub fn screen(&self) -> Vec<String> {
        let guard = match self.parser.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        };
        guard.screen_lines()
    }

    /// The rendered screen as text, rows joined with newlines.
    pub fn screen_text(&self) -> String {
        let guard = match self.parser.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        };
        guard.screen_text()
    }

    /// The retained scrollback, oldest line first.
    pub fn scrollback(&self) -> Vec<String> {
        let guard = match self.parser.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        };
        guard.scrollback_lines()
    }

    /// The retained scrollback as text, lines joined with newlines.
    pub fn scrollback_text(&self) -> String {
        let guard = match self.parser.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        };
        guard.scrollback_text()
    }

    /// Removes every retained scrollback line.
    pub fn clear_scrollback(&self) {
        let mut guard = match self.parser.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        };
        guard.clear_scrollback();
    }

    /// Monotonically incremented parser revision counter.
    pub fn revision(&self) -> u64 {
        let guard = match self.parser.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        };
        guard.revision()
    }

    /// Visible cursor position `(row, col)`, zero based.
    pub fn cursor_position(&self) -> (usize, usize) {
        let guard = match self.parser.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        };
        guard.cursor_position()
    }

    /// Whether the cursor is visible (`?25h`/`?25l`).
    pub fn cursor_visible(&self) -> bool {
        let guard = match self.parser.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        };
        guard.cursor_visible()
    }

    /// Whether bracketed paste mode (`?2004h`/`?2004l`) is active.
    pub fn bracketed_paste(&self) -> bool {
        let guard = match self.parser.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        };
        guard.bracketed_paste()
    }

    /// Whether the session is currently in the alternate screen buffer (`?1049h`).
    pub fn is_alt_screen(&self) -> bool {
        let guard = match self.parser.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        };
        guard.is_alt_screen()
    }

    /// Terminal title reported via OSC 0 / OSC 2.
    pub fn title(&self) -> String {
        let guard = match self.parser.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        };
        guard.title().to_owned()
    }

    /// Bounded visible window of at most `max_scrollback` scrollback lines plus current screen rows.
    pub fn visible_window(&self, max_scrollback: usize) -> Vec<String> {
        let guard = match self.parser.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        };
        guard.visible_window(max_scrollback)
    }
}

impl Drop for TerminalSession {
    fn drop(&mut self) {
        // A dropped session must not leave a running child behind. The child
        // is reaped by the background waiter, so no zombie is left either.
        if matches!(self.status(), SessionStatus::Running) {
            let _ = self.process.signal(TerminalSignal::SIGKILL);
        }
    }
}

/// Spawns the process with the backend selected by `preference`.
async fn spawn_process(
    spec: &SpawnSpec,
    preference: BackendPreference,
) -> Result<Box<dyn TerminalProcess>> {
    match preference {
        BackendPreference::Pty => PtyBackend::new().spawn(spec).await,
        BackendPreference::Pipe => PipeBackend::new().spawn(spec).await,
        BackendPreference::Auto => {
            let pty = PtyBackend::new();
            if pty.is_available() {
                match pty.spawn(spec).await {
                    Ok(process) => Ok(process),
                    Err(error) => {
                        tracing::warn!(
                            backend = "pty",
                            %error,
                            "falling back to the pipe terminal backend"
                        );
                        PipeBackend::new().spawn(spec).await
                    }
                }
            } else {
                PipeBackend::new().spawn(spec).await
            }
        }
    }
}

/// Reads one chunk from the terminal reader.
async fn read_chunk<R>(reader: &mut R, buffer: &mut [u8]) -> std::io::Result<usize>
where
    R: tokio::io::AsyncRead + Unpin,
{
    tokio::io::AsyncReadExt::read(reader, buffer).await
}
