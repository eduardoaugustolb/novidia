//! Port de `pi-tui/program-resume.ts` (OSC 7577 com HMAC-SHA256 simplificado
//! para o formato `mac=sha256(body + ":" + token)` do TS).

use sha2::{Digest, Sha256};

#[derive(Debug, Clone)]
pub struct ProgramResumeCommand {
    pub argv: Vec<String>,
    pub cwd: Option<String>,
}

pub trait ProgramResumeSender {
    fn send(&mut self, sequence: &str);
}

fn has_control(s: &str) -> bool {
    s.chars().any(|c| {
        let cp = c as u32;
        cp < 0x20 || cp == 0x7f || (0x80..=0x9f).contains(&cp)
    })
}

fn valid_argv0(arg0: &str) -> bool {
    if arg0.is_empty() || arg0.starts_with('-') {
        return false;
    }
    if arg0.contains('/') {
        arg0.starts_with('/')
    } else {
        true
    }
}

fn b64(s: &str) -> String {
    crate::pi_tui::terminal_image::base64_encode(s.as_bytes())
}

/// Extrai (e apaga) o token de `OSC7577_TOKEN` do ambiente, como no TS.
pub fn take_program_resume_token() -> Option<String> {
    match std::env::var("OSC7577_TOKEN") {
        Ok(v) if !v.is_empty() => {
            std::env::remove_var("OSC7577_TOKEN");
            Some(v)
        }
        _ => None,
    }
}

pub fn format_program_resume(
    pid: u32,
    epoch_sec: u64,
    command: &ProgramResumeCommand,
    token: &str,
) -> Option<String> {
    if command.argv.is_empty() || command.argv.len() > 64 {
        return None;
    }
    if command.argv.iter().any(|a| has_control(a)) {
        return None;
    }
    if !valid_argv0(&command.argv[0]) {
        return None;
    }
    if let Some(cwd) = &command.cwd {
        if has_control(cwd) || !cwd.starts_with('/') {
            return None;
        }
    }
    let argv_part = command
        .argv
        .iter()
        .map(|a| b64(a))
        .collect::<Vec<_>>()
        .join(",");
    let mut body = format!("pid={}:time={}:argv={}", pid, epoch_sec, argv_part);
    if let Some(cwd) = &command.cwd {
        body.push_str(&format!(":cwd={}", b64(cwd)));
    }
    let mut hasher = Sha256::new();
    hasher.update(format!("{}:{}", body, token).as_bytes());
    let mac_hex = hex_lower(&hasher.finalize());
    let seq = format!("\x1b]7577;{}:mac={}\x1b\\", body, mac_hex);
    if seq.len() > 2048 {
        return None;
    }
    Some(seq)
}

pub fn format_program_resume_clear(pid: u32, epoch_sec: u64, token: &str) -> String {
    let body = format!("pid={}:time={}:clear=1", pid, epoch_sec);
    let mut hasher = Sha256::new();
    hasher.update(format!("{}:{}", body, token).as_bytes());
    let mac_hex = hex_lower(&hasher.finalize());
    format!("\x1b]7577;{}:mac={}\x1b\\", body, mac_hex)
}

fn hex_lower(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{:02x}", b)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_with_mac() {
        let cmd = ProgramResumeCommand {
            argv: vec!["pi".into(), "--resume".into()],
            cwd: Some("/home/u/proj".into()),
        };
        let seq = format_program_resume(123, 1700000000, &cmd, "tok").expect("seq");
        assert!(
            seq.starts_with("\x1b]7577;pid=123:time=1700000000:argv=cGk=,"),
            "{seq:?}"
        );
        assert!(seq.contains(":mac="));
        assert!(seq.ends_with("\x1b\\"));
        let bad = ProgramResumeCommand {
            argv: vec!["-bad".into()],
            cwd: None,
        };
        assert!(format_program_resume(1, 1, &bad, "t").is_none());
        let clear = format_program_resume_clear(123, 5, "tok");
        assert!(clear.contains(":clear=1:mac="), "{clear:?}");
    }
}
