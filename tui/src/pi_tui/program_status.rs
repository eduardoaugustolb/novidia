//! Port de `pi-tui/program-status.ts` (OSC 7501).

pub const PROGRAM_STATUS_QUERY: &str = "\x1b]7501;?\x1b\\";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProgramStatusState {
    Idle,
    Working,
    Blocked,
    Done,
    Error,
    Clear,
}

impl ProgramStatusState {
    pub fn as_str(&self) -> &'static str {
        match self {
            ProgramStatusState::Idle => "idle",
            ProgramStatusState::Working => "working",
            ProgramStatusState::Blocked => "blocked",
            ProgramStatusState::Done => "done",
            ProgramStatusState::Error => "error",
            ProgramStatusState::Clear => "clear",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProgramStatusKind {
    Permission,
    Question,
    Auth,
}

#[derive(Debug, Clone)]
pub struct ProgramStatus {
    pub state: ProgramStatusState,
    pub app: Option<String>,
    pub kind: Option<ProgramStatusKind>,
    pub id: Option<String>,
    pub title: Option<String>,
    pub msg: Option<String>,
}

impl ProgramStatus {
    pub fn new(state: ProgramStatusState) -> Self {
        Self {
            state,
            app: None,
            kind: None,
            id: None,
            title: None,
            msg: None,
        }
    }
}

fn valid_token(s: &str, max_len: usize) -> bool {
    !s.is_empty()
        && s.chars().count() <= max_len
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '+' | '-'))
}

fn sanitize(text: &str) -> String {
    text.chars()
        .map(|c| {
            let cp = c as u32;
            if cp < 0x20 || (0x7f..=0x9f).contains(&cp) {
                ' '
            } else {
                c
            }
        })
        .collect::<String>()
        .trim()
        .to_string()
}

fn truncate_bytes(s: &str, max: usize) -> String {
    let mut out = String::new();
    for c in s.chars() {
        if out.len() + c.len_utf8() > max {
            break;
        }
        out.push(c);
    }
    out
}

pub fn format_program_status(status: &ProgramStatus) -> Result<String, String> {
    let mut out = format!("\x1b]7501;state={}", status.state.as_str());
    if let Some(app) = &status.app {
        if valid_token(app, 32) {
            out.push_str(&format!(":app={}", app));
        }
    }
    if status.state == ProgramStatusState::Blocked {
        if let Some(kind) = &status.kind {
            let k = match kind {
                ProgramStatusKind::Permission => "permission",
                ProgramStatusKind::Question => "question",
                ProgramStatusKind::Auth => "auth",
            };
            out.push_str(&format!(":kind={}", k));
        }
    }
    if let Some(id) = &status.id {
        let segments: Vec<&str> = id.split('/').collect();
        if id.chars().count() > 128
            || segments
                .iter()
                .any(|s| s.is_empty() || s.chars().count() > 32 || segments.len() > 8)
        {
            return Err(format!("invalid program status id: {}", id));
        }
        out.push_str(&format!(":id={}", id));
    }
    if let Some(title) = &status.title {
        let clean = truncate_bytes(&sanitize(title), 192);
        out.push_str(&format!(":title={}", base64_encode(clean.as_bytes())));
    }
    if let Some(msg) = &status.msg {
        let clean = truncate_bytes(&sanitize(msg), 2048);
        out.push_str(&format!(":msg={}", base64_encode(clean.as_bytes())));
    }
    out.push_str("\x1b\\");
    Ok(out)
}

pub fn is_program_status_reply(data: &str) -> bool {
    // ^\x1b\]7501;\?[^\x07\x1b]*(?:\x07|\x1b\\)$
    let Some(rest) = data.strip_prefix("\x1b]7501;?") else {
        return false;
    };
    if let Some(body) = rest.strip_suffix('\x07') {
        !body.contains('\x07') && !body.contains('\x1b')
    } else if let Some(body) = rest.strip_suffix("\x1b\\") {
        !body.contains('\x07') && !body.contains('\x1b')
    } else {
        false
    }
}

fn base64_encode(data: &[u8]) -> String {
    crate::pi_tui::terminal_image::base64_encode(data)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_and_validates() {
        let mut s = ProgramStatus::new(ProgramStatusState::Blocked);
        s.kind = Some(ProgramStatusKind::Permission);
        s.title = Some("Allow?".into());
        let out = format_program_status(&s).unwrap();
        assert!(
            out.starts_with("\x1b]7501;state=blocked:kind=permission:title="),
            "{out:?}"
        );
        assert!(out.ends_with("\x1b\\"));
        assert!(is_program_status_reply("\x1b]7501;?yes\x07"));
        assert!(!is_program_status_reply("\x1b]7501;nope"));
    }
}
