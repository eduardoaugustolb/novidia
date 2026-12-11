//! Port de `tui/src/clipboard.ts`: leitura via wl-paste/xclip no Linux.
//! O fallback nativo (`native-platform` do pi-tui) não é portado — nesses
//! casos retornamos None, como quando o helper nativo está indisponível.

use std::process::Command;
use std::time::Duration;

pub const MAX_CLIPBOARD_IMAGE_BYTES: usize = 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClipboardFormat {
    Png,
    Text,
}

impl ClipboardFormat {
    pub fn mime(&self) -> &'static str {
        match self {
            ClipboardFormat::Png => "image/png",
            ClipboardFormat::Text => "text/plain",
        }
    }
}

#[derive(Debug, Clone)]
pub enum ClipboardContent {
    Image(Vec<u8>),
    Text(String),
}

fn run_reader(program: &str, args: &[&str], timeout_ms: u64) -> Result<Vec<u8>, String> {
    let mut child = Command::new(program)
        .args(args)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .spawn()
        .map_err(|e| e.to_string())?;
    let deadline = std::time::Instant::now() + Duration::from_millis(timeout_ms);
    loop {
        match child.try_wait() {
            Ok(Some(_status)) => break,
            Ok(None) => {
                if std::time::Instant::now() >= deadline {
                    let _ = child.kill();
                    return Err("timeout".to_string());
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            Err(e) => return Err(e.to_string()),
        }
    }
    use std::io::Read;
    let mut out = Vec::new();
    if let Some(mut stdout) = child.stdout.take() {
        let _ = stdout.read_to_end(&mut out);
    }
    if out.len() > MAX_CLIPBOARD_IMAGE_BYTES + 1 {
        return Err("Clipboard content exceeds 1 MiB.".to_string());
    }
    Ok(out)
}

pub fn read_clipboard(format: ClipboardFormat) -> Result<Option<ClipboardContent>, String> {
    let is_linux = cfg!(target_os = "linux");
    if is_linux {
        let wayland = std::env::var_os("WAYLAND_DISPLAY").is_some();
        let x11 = std::env::var_os("DISPLAY").is_some();
        if wayland {
            match run_reader("wl-paste", &["--no-newline", "--type", format.mime()], 1500) {
                Ok(bytes) => return Ok(Some(to_content(format, bytes))),
                Err(e) => {
                    if e == "Clipboard content exceeds 1 MiB." {
                        return Err(e);
                    }
                }
            }
        }
        if x11 {
            let target = if format == ClipboardFormat::Text {
                "UTF8_STRING"
            } else {
                format.mime()
            };
            match run_reader(
                "xclip",
                &["-selection", "clipboard", "-t", target, "-o"],
                1500,
            ) {
                Ok(bytes) => return Ok(Some(to_content(format, bytes))),
                Err(e) => {
                    if e == "Clipboard content exceeds 1 MiB." {
                        return Err(e);
                    }
                }
            }
        }
    }
    Ok(None)
}

fn to_content(format: ClipboardFormat, bytes: Vec<u8>) -> ClipboardContent {
    match format {
        ClipboardFormat::Png => ClipboardContent::Image(bytes),
        ClipboardFormat::Text => {
            ClipboardContent::Text(String::from_utf8_lossy(&bytes).into_owned())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats() {
        assert_eq!(ClipboardFormat::Png.mime(), "image/png");
        assert_eq!(MAX_CLIPBOARD_IMAGE_BYTES, 1024 * 1024);
    }
}
