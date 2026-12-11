//! Port de `pi-tui/terminal-colors.ts`: parse de respostas OSC 10/11/4 e do
//! relatório de esquema (DEC 997).

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RgbColor {
    pub r: u8,
    pub g: u8,
    pub b: u8,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TerminalColorScheme {
    Dark,
    Light,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct TerminalColors {
    pub foreground: Option<RgbColor>,
    pub background: Option<RgbColor>,
    /// Presente somente quando as 16 cores da paleta foram reportadas.
    pub palette: Option<Vec<RgbColor>>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum OscColorTarget {
    Foreground,
    Background,
    Palette(u8),
}

fn hex_val(s: &str) -> Option<u32> {
    u32::from_str_radix(s, 16).ok()
}

fn scale_component(v: u32, digits: usize) -> u8 {
    let max = (16u32.pow(digits as u32) - 1) as f64;
    (((v as f64 / max) * 255.0).round()).clamp(0.0, 255.0) as u8
}

pub fn parse_osc_color_value(value: &str) -> Option<RgbColor> {
    if let Some(hex) = value.strip_prefix('#') {
        return match hex.len() {
            6 => Some(RgbColor {
                r: hex_val(&hex[0..2])? as u8,
                g: hex_val(&hex[2..4])? as u8,
                b: hex_val(&hex[4..6])? as u8,
            }),
            12 => Some(RgbColor {
                r: scale_component(hex_val(&hex[0..4])?, 4),
                g: scale_component(hex_val(&hex[4..8])?, 4),
                b: scale_component(hex_val(&hex[8..12])?, 4),
            }),
            9 => Some(RgbColor {
                r: scale_component(hex_val(&hex[0..3])?, 3),
                g: scale_component(hex_val(&hex[3..6])?, 3),
                b: scale_component(hex_val(&hex[6..9])?, 3),
            }),
            _ => None,
        };
    }
    let body = value
        .strip_prefix("rgba:")
        .or_else(|| value.strip_prefix("rgb:"))?;
    let parts: Vec<&str> = body.split('/').collect();
    if parts.len() < 3 {
        return None;
    }
    let parse_part = |p: &str| -> Option<u8> {
        if p.len() >= 2 && p.chars().all(|c| c.is_ascii_hexdigit()) {
            if p.len() == 2 {
                hex_val(p).map(|v| v as u8)
            } else {
                hex_val(p).map(|v| scale_component(v, p.len()))
            }
        } else if !p.is_empty() && p.chars().all(|c| c.is_ascii_digit()) {
            let v: f64 = p.parse().ok()?;
            Some(v.clamp(0.0, 255.0) as u8)
        } else {
            None
        }
    };
    Some(RgbColor {
        r: parse_part(parts[0])?,
        g: parse_part(parts[1])?,
        b: parse_part(parts[2])?,
    })
}

/// Parseia `ESC]10;valor(BEL|ESC\)` / `11` / `4;n` (âncoras como no TS).
pub fn parse_osc_color_response(data: &str) -> Option<(OscColorTarget, RgbColor)> {
    let rest = data.strip_prefix("\x1b]")?;
    let head = rest
        .strip_suffix('\x07')
        .or_else(|| rest.strip_suffix("\x1b\\"))?;
    let (target, value) = if let Some(v) = head.strip_prefix("10;") {
        (OscColorTarget::Foreground, v)
    } else if let Some(v) = head.strip_prefix("11;") {
        (OscColorTarget::Background, v)
    } else {
        let v4 = head.strip_prefix("4;")?;
        let semi = v4.find(';')?;
        let idx: u8 = v4[..semi].parse().ok()?;
        (OscColorTarget::Palette(idx), &v4[semi + 1..])
    };
    Some((target, parse_osc_color_value(value)?))
}

/// `^(?:ESC[?997;(1|2)n)+$` → 2 = light, 1 = dark.
pub fn parse_terminal_color_scheme_report(data: &str) -> Option<TerminalColorScheme> {
    if data.is_empty() {
        return None;
    }
    let mut rest = data;
    let mut scheme: Option<TerminalColorScheme> = None;
    while !rest.is_empty() {
        let after = rest.strip_prefix("\x1b[?997;")?;
        let (digit, tail) = after.split_at(1);
        scheme = Some(match digit {
            "1" => TerminalColorScheme::Dark,
            "2" => TerminalColorScheme::Light,
            _ => return None,
        });
        rest = tail.strip_prefix('n')?;
    }
    scheme
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn osc_parse() {
        let (t, c) = parse_osc_color_response("\x1b]11;rgb:12/34/56\x07").unwrap();
        assert_eq!(t, OscColorTarget::Background);
        assert_eq!(
            c,
            RgbColor {
                r: 0x12,
                g: 0x34,
                b: 0x56
            }
        );
        let (t2, c2) = parse_osc_color_response("\x1b]4;5;#010203\x1b\\").unwrap();
        assert_eq!(t2, OscColorTarget::Palette(5));
        assert_eq!(c2, RgbColor { r: 1, g: 2, b: 3 });
        assert_eq!(
            parse_terminal_color_scheme_report("\x1b[?997;2n"),
            Some(TerminalColorScheme::Light)
        );
        assert_eq!(
            parse_terminal_color_scheme_report("\x1b[?997;1n"),
            Some(TerminalColorScheme::Dark)
        );
    }
}
