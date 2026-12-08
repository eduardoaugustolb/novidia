//! PTY backed terminal process for Linux.
//!
//! The backend allocates a pseudo terminal with [`nix::pty::openpty`], starts
//! the child in a new session with the slave as its controlling terminal and
//! exposes the master side to the session layer. Resizing uses `TIOCSWINSZ`,
//! exactly like the reference harness node-pty backend.

use std::future::Future;
use std::io;
use std::os::fd::{AsRawFd, OwnedFd};
use std::pin::Pin;
use std::process::Stdio;

use nix::pty::{Winsize, openpty};
use nix::sys::termios::Termios;
use tokio::io::{AsyncRead, AsyncWrite, AsyncWriteExt};
use tokio::process::Command;
use tokio::sync::{Mutex, watch};

use crate::backend::{ExitStatus, SpawnFuture, TerminalBackend, TerminalProcess, TerminalSignal};
use crate::config::SpawnSpec;
use crate::error::{Result, TerminalError};
use crate::io::{FdReader, FdWriter};
use crate::process::{
    apply_env, child_pid, dup_owned, exit_status_from, raw_fd, set_cloexec, set_winsize,
    signal_group,
};

/// Backend that executes the child attached to a real pseudo terminal.
#[derive(Debug, Clone, Copy, Default)]
pub struct PtyBackend;

impl PtyBackend {
    /// Creates the backend.
    pub fn new() -> Self {
        PtyBackend
    }
}

impl TerminalBackend for PtyBackend {
    fn type_name(&self) -> &'static str {
        "pty"
    }

    fn is_available(&self) -> bool {
        std::path::Path::new("/dev/ptmx").exists()
    }

    fn spawn<'a>(&'a self, spec: &'a SpawnSpec) -> SpawnFuture<'a> {
        Box::pin(async move { spawn_pty(spec).await })
    }
}

/// A live PTY session.
struct PtyProcess {
    master: OwnedFd,
    reader: Mutex<Option<Box<dyn AsyncRead + Send + Unpin>>>,
    writer: Mutex<Option<Box<dyn AsyncWrite + Send + Unpin>>>,
    pid: i32,
    exit: watch::Sender<Option<ExitStatus>>,
}

impl PtyProcess {
    async fn write_bytes(&self, data: &[u8]) -> Result<()> {
        let mut guard = self.writer.lock().await;
        let writer = guard.as_mut().ok_or(TerminalError::Closed)?;
        writer
            .write_all(data)
            .await
            .map_err(|source| TerminalError::io("write", source))?;
        writer
            .flush()
            .await
            .map_err(|source| TerminalError::io("flush", source))?;
        Ok(())
    }
}

impl TerminalProcess for PtyProcess {
    fn backend_name(&self) -> &'static str {
        "pty"
    }

    fn pid(&self) -> Option<i32> {
        Some(self.pid)
    }

    fn write<'a>(
        &'a self,
        data: &'a [u8],
    ) -> Pin<Box<dyn Future<Output = Result<()>> + Send + 'a>> {
        Box::pin(self.write_bytes(data))
    }

    fn resize(&self, rows: u16, cols: u16) -> Result<()> {
        set_winsize(raw_fd(&self.master), rows, cols).map_err(|source| TerminalError::Pty {
            operation: "resize",
            source,
        })
    }

    fn signal(&self, signal: TerminalSignal) -> Result<()> {
        signal_group(self.pid, signal)
    }

    fn take_reader(&self) -> Result<Box<dyn AsyncRead + Send + Unpin>> {
        let mut guard = self.reader.try_lock().map_err(|_| TerminalError::Closed)?;
        guard.take().ok_or(TerminalError::Closed)
    }

    fn close_stdin(&self) -> Pin<Box<dyn Future<Output = Result<()>> + Send + '_>> {
        // A pseudo terminal has no separate stdin: send the end-of-file
        // character, which makes a canonical-mode reader observe EOF.
        Box::pin(self.write_bytes(&[0x04]))
    }

    fn subscribe_exit(&self) -> watch::Receiver<Option<ExitStatus>> {
        self.exit.subscribe()
    }
}

/// Allocates a PTY pair and starts `spec` inside it.
async fn spawn_pty(spec: &SpawnSpec) -> Result<Box<dyn TerminalProcess>> {
    let winsize = Winsize {
        ws_row: spec.rows,
        ws_col: spec.cols,
        ws_xpixel: 0,
        ws_ypixel: 0,
    };
    let pair = openpty(Some(&winsize), None::<&Termios>).map_err(|error| TerminalError::Pty {
        operation: "open",
        source: io::Error::from_raw_os_error(error as i32),
    })?;
    let master = pair.master;
    let slave = pair.slave;
    // Neither descriptor may leak into the child process.
    set_cloexec(&master).map_err(|source| TerminalError::Pty {
        operation: "cloexec",
        source,
    })?;
    set_cloexec(&slave).map_err(|source| TerminalError::Pty {
        operation: "cloexec",
        source,
    })?;
    let slave_fd = slave.as_raw_fd();

    let mut command = Command::new(&spec.program);
    command.args(&spec.args);
    if let Some(cwd) = &spec.cwd {
        command.current_dir(cwd);
    }
    apply_env(&mut command, spec);
    if !spec.env.contains_key("TERM") {
        command.env("TERM", crate::config::DEFAULT_TERM);
    }
    if !spec.env.contains_key("COLORTERM") {
        command.env("COLORTERM", crate::config::DEFAULT_COLORTERM);
    }
    // The child keeps the parent's stdio until `pre_exec` installs the slave.
    command.stdin(Stdio::inherit());
    command.stdout(Stdio::inherit());
    command.stderr(Stdio::inherit());
    // A dropped session must not leave the child running.
    command.kill_on_drop(true);

    // SAFETY: the closure only calls async-signal-safe libc functions.
    unsafe {
        command.pre_exec(move || {
            if libc::dup2(slave_fd, libc::STDIN_FILENO) < 0
                || libc::dup2(slave_fd, libc::STDOUT_FILENO) < 0
                || libc::dup2(slave_fd, libc::STDERR_FILENO) < 0
            {
                return Err(io::Error::last_os_error());
            }
            if libc::setsid() < 0 {
                return Err(io::Error::last_os_error());
            }
            if libc::ioctl(libc::STDIN_FILENO, libc::TIOCSCTTY as _, 0) < 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        });
    }

    let mut child = command.spawn().map_err(|source| TerminalError::Spawn {
        program: spec.program.display().to_string(),
        source,
    })?;
    let pid = child_pid(child.id(), &spec.program.display().to_string())?;

    // The parent must not hold the slave open, otherwise the master never
    // reports end of file when the child exits.
    drop(slave);

    let reader_fd = dup_owned(raw_fd(&master)).map_err(|source| TerminalError::Pty {
        operation: "dup",
        source,
    })?;
    let writer_fd = dup_owned(raw_fd(&master)).map_err(|source| TerminalError::Pty {
        operation: "dup",
        source,
    })?;
    let reader = FdReader::new(reader_fd).map_err(|source| TerminalError::Pty {
        operation: "read",
        source,
    })?;
    let writer = FdWriter::new(writer_fd).map_err(|source| TerminalError::Pty {
        operation: "write",
        source,
    })?;

    let (exit, _exit_rx) = watch::channel(None::<ExitStatus>);
    let exit_task = exit.clone();
    tokio::spawn(async move {
        let status = child.wait().await;
        let status = match status {
            Ok(status) => exit_status_from(&status),
            Err(_) => ExitStatus::from_code(-1),
        };
        let _ = exit_task.send(Some(status));
    });

    Ok(Box::new(PtyProcess {
        master,
        reader: Mutex::new(Some(Box::new(reader))),
        writer: Mutex::new(Some(Box::new(writer))),
        pid,
        exit,
    }))
}
