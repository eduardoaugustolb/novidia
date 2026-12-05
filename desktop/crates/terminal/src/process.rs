//! Shared helpers for spawning and supervising child processes.

use std::io;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};

use nix::sys::signal::{Signal, killpg};
use nix::unistd::Pid;
use tokio::process::Command;

use crate::backend::{ExitStatus, TerminalSignal};
use crate::config::SpawnSpec;
use crate::error::{Result, TerminalError};

/// Applies the environment of `spec` to `command`.
///
/// When the parent environment is inherited the explicit entries are applied
/// on top of it, mirroring the reference harness subprocess seam where
/// caller supplied variables always win.
pub fn apply_env(command: &mut Command, spec: &SpawnSpec) {
    if !spec.inherit_env {
        command.env_clear();
    }
    for (key, value) in &spec.env {
        command.env(key, value);
    }
}

/// Converts a process exit status into the crate representation.
pub fn exit_status_from(status: &std::process::ExitStatus) -> ExitStatus {
    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt;
        if let Some(signal) = status.signal() {
            return ExitStatus::from_signal(signal);
        }
    }
    ExitStatus::from_code(status.code().unwrap_or(-1))
}

/// Duplicates an owned file descriptor.
pub fn dup_owned(fd: RawFd) -> io::Result<OwnedFd> {
    // SAFETY: `fd` is a valid open descriptor.
    let duplicated = unsafe { libc::dup(fd) };
    if duplicated < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: `dup` returned a fresh owned descriptor.
    Ok(unsafe { OwnedFd::from_raw_fd(duplicated) })
}

/// Marks a descriptor as close-on-exec.
///
/// The PTY master must not leak into the child process, and the duplicated
/// slave descriptor must not survive the `exec` of the child.
pub fn set_cloexec(fd: &OwnedFd) -> io::Result<()> {
    use std::os::fd::AsRawFd;
    // SAFETY: `fd` is a valid open descriptor.
    let flags = unsafe { libc::fcntl(fd.as_raw_fd(), libc::F_GETFD) };
    if flags < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: `fd` is a valid open descriptor.
    if unsafe { libc::fcntl(fd.as_raw_fd(), libc::F_SETFD, flags | libc::FD_CLOEXEC) } < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// Delivers `signal` to the process group led by `pid`.
///
/// A missing process group is not an error: the process already exited.
pub fn signal_group(pid: i32, signal: TerminalSignal) -> Result<()> {
    let raw = Signal::try_from(signal.as_raw()).map_err(|_| TerminalError::Signal {
        signal,
        source: io::Error::new(io::ErrorKind::InvalidInput, "unsupported signal"),
    })?;
    match killpg(Pid::from_raw(pid), raw) {
        Ok(()) => Ok(()),
        Err(nix::errno::Errno::ESRCH) => Ok(()),
        Err(error) => Err(TerminalError::Signal {
            signal,
            source: io::Error::from_raw_os_error(error as i32),
        }),
    }
}

/// Reads the process id of a child, failing when the child already vanished.
pub fn child_pid(pid: Option<u32>, program: &str) -> Result<i32> {
    pid.map(|value| value as i32)
        .ok_or_else(|| TerminalError::Spawn {
            program: program.to_owned(),
            source: io::Error::new(
                io::ErrorKind::NotFound,
                "child process exited before it could be observed",
            ),
        })
}

/// Sets the window size of a terminal.
pub fn set_winsize(fd: RawFd, rows: u16, cols: u16) -> io::Result<()> {
    let size = libc::winsize {
        ws_row: rows,
        ws_col: cols,
        ws_xpixel: 0,
        ws_ypixel: 0,
    };
    // SAFETY: `size` is a valid `winsize` value and `fd` is an open descriptor.
    let result = unsafe { libc::ioctl(fd, libc::TIOCSWINSZ, &size) };
    if result < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// Returns the raw descriptor of `fd`.
pub fn raw_fd(fd: &OwnedFd) -> RawFd {
    fd.as_raw_fd()
}
