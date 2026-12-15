//! Port de `tui/src/palette.ts` (tema único, sem variante light).

pub const PALETTE: &[(&str, &str)] = &[
    ("ink", "#f3faf7"),
    ("accent", "#a3ead3"),
    ("muted", "#b3ccc3"),
    ("dim", "#8dafa4"),
    ("line", "#305049"),
    ("canvas", "#0b1918"),
    ("surface", "#102320"),
    ("border", "#609c8c"),
    ("warning", "#d8aa6d"),
    ("success", "#a8c99b"),
    ("info", "#a9c6dc"),
    ("error", "#e1a19a"),
];

pub const ACCENT_TRUECOLOR: &str = "38;2;163;234;211";

fn hex_to_rgb(hex: &str) -> Option<(u8, u8, u8)> {
    let h = hex.strip_prefix('#')?;
    if h.len() != 6 {
        return None;
    }
    Some((
        u8::from_str_radix(&h[0..2], 16).ok()?,
        u8::from_str_radix(&h[2..4], 16).ok()?,
        u8::from_str_radix(&h[4..6], 16).ok()?,
    ))
}

pub fn fg(color: &str, text: &str, enabled: bool) -> String {
    if !enabled {
        return text.to_string();
    }
    let hex = PALETTE
        .iter()
        .find(|(name, _)| *name == color)
        .map(|(_, v)| *v)
        .unwrap_or(color);
    match hex_to_rgb(hex) {
        Some((r, g, b)) => format!("\x1b[38;2;{};{};{}m{}\x1b[39m", r, g, b, text),
        None => text.to_string(),
    }
}

pub fn bold(text: &str, enabled: bool) -> String {
    if enabled {
        format!("\x1b[1m{}\x1b[22m", text)
    } else {
        text.to_string()
    }
}

pub fn dim(text: &str, enabled: bool) -> String {
    if enabled {
        format!("\x1b[2m{}\x1b[22m", text)
    } else {
        text.to_string()
    }
}

pub fn use_color() -> bool {
    match std::env::var("NO_COLOR") {
        Ok(v) if !v.is_empty() => false,
        _ => is_stdout_tty(),
    }
}

pub fn is_stdout_tty() -> bool {
    use std::io::IsTerminal;
    std::io::stdout().is_terminal()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fg_bold_dim() {
        assert_eq!(fg("accent", "x", true), "\x1b[38;2;163;234;211mx\x1b[39m");
        assert_eq!(fg("accent", "x", false), "x");
        assert_eq!(bold("x", true), "\x1b[1mx\x1b[22m");
        assert_eq!(dim("x", true), "\x1b[2mx\x1b[22m");
        assert_eq!(fg("#010203", "x", true), "\x1b[38;2;1;2;3mx\x1b[39m");
    }
}
