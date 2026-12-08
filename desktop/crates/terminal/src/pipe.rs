//! Pipe backed terminal process used when no pseudo terminal is available.
//!
//! The backend implements the same [`TerminalProcess`] contract as the PTY
//! backend: it spawns a regular child process with pipes for stdin, stdout and
//! stderr, merges stderr into the output stream and exposes an exit status.
//! Resizing is a no-op because pipes have no window size.

use std::future::Future;
use std::pin::Pin;
use std::process::Stdio;

use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt};
use tokio::process::{ChildStdin, Command};
use tokio::sync::{Mutex, mpsc, watch};

use crate::backend::{ExitStatus, SpawnFuture, TerminalBackend, TerminalProcess, TerminalSignal};
use crate::config::SpawnSpec;
use crate::error::{Result, TerminalError};
use crate::io::ChannelReader;
use crate::process::{apply_env, child_pid, exit_status_from, signal_group};

/// Backend that executes the child with plain pipes.
#[derive(Debug, Clone, Copy, Default)]
pub struct PipeBackend;

impl PipeBackend {
    /// Creates the backend.
    pub fn new() -> Self {
        PipeBackend
    }
}

impl TerminalBackend for PipeBackend {
    fn type_name(&self) -> &'static str {
        "pipe"
    }

    fn is_available(&self) -> bool {
        true
    }

    fn spawn<'a>(&'a self, spec: &'a SpawnSpec) -> SpawnFuture<'a> {
        Box::pin(async move { spawn_pipe(spec).await })
    }
}

/// A live pipe backed process.
struct PipeProcess {
    stdin: Mutex<Option<ChildStdin>>,
    reader: Mutex<Option<Box<dyn AsyncRead + Send + Unpin>>>,
    pid: i32,
    exit: watch::Sender<Option<ExitStatus>>,
}

impl TerminalProcess for PipeProcess {
    fn backend_name(&self) -> &'static str {
        "pipe"
    }

    fn pid(&self) -> Option<i32> {
        Some(self.pid)
    }

    fn write<'a>(
        &'a self,
        data: &'a [u8],
    ) -> Pin<Box<dyn Future<Output = Result<()>> + Send + 'a>> {
        Box::pin(async move {
            let mut guard = self.stdin.lock().await;
            let stdin = guard.as_mut().ok_or(TerminalError::Closed)?;
            stdin
                .write_all(data)
                .await
                .map_err(|source| TerminalError::io("write", source))?;
            stdin
                .flush()
                .await
                .map_err(|source| TerminalError::io("flush", source))?;
            Ok(())
        })
    }

    fn resize(&self, _rows: u16, _cols: u16) -> Result<()> {
        Ok(())
    }

    fn signal(&self, signal: TerminalSignal) -> Result<()> {
        signal_group(self.pid, signal)
    }

    fn take_reader(&self) -> Result<Box<dyn AsyncRead + Send + Unpin>> {
        let mut guard = self.reader.try_lock().map_err(|_| TerminalError::Closed)?;
        guard.take().ok_or(TerminalError::Closed)
    }

    fn close_stdin(&self) -> Pin<Box<dyn Future<Output = Result<()>> + Send + '_>> {
        Box::pin(async move {
            let mut guard = self.stdin.lock().await;
            guard.take();
            Ok(())
        })
    }

    fn subscribe_exit(&self) -> watch::Receiver<Option<ExitStatus>> {
        self.exit.subscribe()
    }
}

/// Spawns `spec` with pipes attached to stdin, stdout and stderr.
async fn spawn_pipe(spec: &SpawnSpec) -> Result<Box<dyn TerminalProcess>> {
    let mut command = Command::new(&spec.program);
    command.args(&spec.args);
    if let Some(cwd) = &spec.cwd {
        command.current_dir(cwd);
    }
    apply_env(&mut command, spec);
    command.stdin(Stdio::piped());
    command.stdout(Stdio::piped());
    command.stderr(Stdio::piped());
    // Own process group, so signals reach the whole child tree.
    command.process_group(0);
    // A dropped session must not leave the child running.
    command.kill_on_drop(true);

    let mut child = command.spawn().map_err(|source| TerminalError::Spawn {
        program: spec.program.display().to_string(),
        source,
    })?;
    let pid = child_pid(child.id(), &spec.program.display().to_string())?;

    let stdin = child.stdin.take();
    let stdout = child.stdout.take();
    let stderr = child.stderr.take();

    let (sender, receiver) = mpsc::channel::<Vec<u8>>(64);
    if let Some(stdout) = stdout {
        spawn_forwarder(stdout, sender.clone());
    }
    if let Some(stderr) = stderr {
        spawn_forwarder(stderr, sender);
    }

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

    Ok(Box::new(PipeProcess {
        stdin: Mutex::new(stdin),
        reader: Mutex::new(Some(Box::new(ChannelReader::new(receiver)))),
        pid,
        exit,
    }))
}

/// Forwards everything read from `source` into `sender`.
fn spawn_forwarder<R>(mut source: R, sender: mpsc::Sender<Vec<u8>>)
where
    R: AsyncRead + Unpin + Send + 'static,
{
    tokio::spawn(async move {
        let mut buffer = vec![0_u8; 8192];
        loop {
            let read = match source.read(&mut buffer).await {
                Ok(0) => break,
                Ok(read) => read,
                Err(_) => break,
            };
            if sender.send(buffer[..read].to_vec()).await.is_err() {
                break;
            }
        }
    });
}
