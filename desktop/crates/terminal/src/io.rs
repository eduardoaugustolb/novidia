//! Async I/O adapters used by the terminal backends.
//!
//! The PTY master side is a non blocking file descriptor, so it is driven
//! through [`tokio::io::unix::AsyncFd`]. The pipe backend multiplexes stdout
//! and stderr into one ordered byte stream with an in-memory channel.

use std::io;
use std::os::fd::AsRawFd;
use std::pin::Pin;
use std::task::{Context, Poll, ready};

use tokio::io::unix::AsyncFd;
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::sync::mpsc;

/// Reads from a non blocking file descriptor.
#[derive(Debug)]
pub struct FdReader {
    fd: AsyncFd<std::os::fd::OwnedFd>,
}

impl FdReader {
    /// Wraps an owned file descriptor.
    ///
    /// The descriptor is switched to non blocking mode and registered with the
    /// current tokio runtime.
    pub fn new(fd: std::os::fd::OwnedFd) -> io::Result<Self> {
        set_nonblocking(&fd)?;
        // SAFETY: the descriptor is valid, owned and stays open for the
        // lifetime of the returned reader.
        let fd = unsafe { AsyncFd::register(fd) }.map_err(|error| {
            let (_, cause) = error.into_parts();
            cause
        })?;
        Ok(FdReader { fd })
    }
}

impl AsyncRead for FdReader {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        loop {
            let mut guard = match ready!(self.fd.poll_read_ready(cx)) {
                Ok(guard) => guard,
                Err(error) => return Poll::Ready(Err(error)),
            };
            let remaining = buf.remaining();
            // SAFETY: the pointer is only used while the buffer is exclusively
            // borrowed by this call.
            let pointer = unsafe { buf.unfilled_mut().as_mut_ptr() };
            let result = guard.try_io(|inner| {
                let fd = inner.get_ref().as_raw_fd();
                // SAFETY: `pointer` points at `remaining` writable bytes.
                let read = unsafe { libc::read(fd, pointer.cast::<libc::c_void>(), remaining) };
                if read < 0 {
                    Err(io::Error::last_os_error())
                } else {
                    Ok(read as usize)
                }
            });
            match result {
                Ok(Ok(count)) => {
                    buf.advance(count);
                    return Poll::Ready(Ok(()));
                }
                Ok(Err(error)) if error.kind() == io::ErrorKind::WouldBlock => continue,
                Ok(Err(error)) if error.raw_os_error() == Some(libc::EIO) => {
                    // A PTY master reports EIO once the child side is gone.
                    return Poll::Ready(Ok(()));
                }
                Ok(Err(error)) => return Poll::Ready(Err(error)),
                Err(_) => continue,
            }
        }
    }
}

/// Writes to a non blocking file descriptor.
#[derive(Debug)]
pub struct FdWriter {
    fd: AsyncFd<std::os::fd::OwnedFd>,
}

impl FdWriter {
    /// Wraps an owned file descriptor.
    ///
    /// The descriptor is switched to non blocking mode and registered with the
    /// current tokio runtime.
    pub fn new(fd: std::os::fd::OwnedFd) -> io::Result<Self> {
        set_nonblocking(&fd)?;
        // SAFETY: the descriptor is valid, owned and stays open for the
        // lifetime of the returned writer.
        let fd = unsafe { AsyncFd::register(fd) }.map_err(|error| {
            let (_, cause) = error.into_parts();
            cause
        })?;
        Ok(FdWriter { fd })
    }
}

impl AsyncWrite for FdWriter {
    fn poll_write(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        loop {
            let mut guard = match ready!(self.fd.poll_write_ready(cx)) {
                Ok(guard) => guard,
                Err(error) => return Poll::Ready(Err(error)),
            };
            let result = guard.try_io(|inner| {
                let fd = inner.get_ref().as_raw_fd();
                // SAFETY: `buf` is a valid readable slice for the call.
                let written =
                    unsafe { libc::write(fd, buf.as_ptr().cast::<libc::c_void>(), buf.len()) };
                if written < 0 {
                    Err(io::Error::last_os_error())
                } else {
                    Ok(written as usize)
                }
            });
            match result {
                Ok(Ok(count)) => return Poll::Ready(Ok(count)),
                Ok(Err(error)) if error.kind() == io::ErrorKind::WouldBlock => continue,
                Ok(Err(error)) => return Poll::Ready(Err(error)),
                Err(_) => continue,
            }
        }
    }

    fn poll_flush(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Poll::Ready(Ok(()))
    }

    fn poll_shutdown(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Poll::Ready(Ok(()))
    }
}

/// Reads byte chunks produced by one or more producer tasks.
#[derive(Debug)]
pub struct ChannelReader {
    receiver: mpsc::Receiver<Vec<u8>>,
    buffer: Vec<u8>,
    position: usize,
}

impl ChannelReader {
    /// Creates a reader over `receiver`.
    pub fn new(receiver: mpsc::Receiver<Vec<u8>>) -> Self {
        ChannelReader {
            receiver,
            buffer: Vec::new(),
            position: 0,
        }
    }
}

impl AsyncRead for ChannelReader {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        let this = self.get_mut();
        loop {
            if this.position < this.buffer.len() {
                let available = this.buffer.len() - this.position;
                let count = available.min(buf.remaining());
                let chunk = &this.buffer[this.position..this.position + count];
                buf.put_slice(chunk);
                this.position += count;
                if this.position == this.buffer.len() {
                    this.buffer.clear();
                    this.position = 0;
                }
                return Poll::Ready(Ok(()));
            }
            match this.receiver.poll_recv(cx) {
                Poll::Ready(Some(chunk)) => {
                    this.buffer = chunk;
                    this.position = 0;
                }
                Poll::Ready(None) => return Poll::Ready(Ok(())),
                Poll::Pending => return Poll::Pending,
            }
        }
    }
}

/// Puts a file descriptor in non blocking mode.
pub fn set_nonblocking(fd: &std::os::fd::OwnedFd) -> io::Result<()> {
    // SAFETY: `fd` is a valid open descriptor.
    let flags = unsafe { libc::fcntl(fd.as_raw_fd(), libc::F_GETFL) };
    if flags < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: `fd` is a valid open descriptor.
    if unsafe { libc::fcntl(fd.as_raw_fd(), libc::F_SETFL, flags | libc::O_NONBLOCK) } < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}
