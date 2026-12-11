//! Port de `pi-tui/colors.ts`: modelo de cor, parse, mistura (oklch/srgb),
//! quantização 256 e montagem de SGR. O app usa sobretudo hex truecolor;
//! oklch é exato via OkLab, okhsl usa aproximação documentada em PARITY.md.

use super::oklab;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Color {
    Indexed(u8),
    Rgb { r: u8, g: u8, b: u8 },
    Oklch { l: f64, c: f64, h: f64 },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TerminalColorMode {
    Color256,
    Truecolor,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ColorMixSpace {
    #[default]
    Oklch,
    Srgb,
}

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct TextAttributes {
    pub bold: bool,
    pub dim: bool,
    pub italic: bool,
    pub underline: bool,
    pub inverse: bool,
    pub strikethrough: bool,
}

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct TextStyle {
    pub bold: bool,
    pub dim: bool,
    pub italic: bool,
    pub underline: bool,
    pub inverse: bool,
    pub strikethrough: bool,
    pub fg: Option<Color>,
    pub bg: Option<Color>,
}

pub fn indexed_color(index: u8) -> Color {
    Color::Indexed(index)
}

pub fn rgb_color(r: u8, g: u8, b: u8) -> Color {
    Color::Rgb { r, g, b }
}

pub fn oklch_color(l: f64, c: f64, h: f64) -> Result<Color, String> {
    if !(0.0..=1.0).contains(&l) {
        return Err(format!("l must be between 0 and 1: {}", l));
    }
    if c < 0.0 {
        return Err(format!("c must be >= 0: {}", c));
    }
    Ok(Color::Oklch {
        l,
        c,
        h: h.rem_euclid(360.0),
    })
}

pub fn okhsl_color(h: f64, s: f64, l: f64) -> Result<Color, String> {
    if !(0.0..=1.0).contains(&s) {
        return Err(format!("s must be between 0 and 1: {}", s));
    }
    if !(0.0..=1.0).contains(&l) {
        return Err(format!("l must be between 0 and 1: {}", l));
    }
    // Conversão okhsl->oklch aproximada (ver PARITY.md): trata s como
    // fração da crominância máxima aproximada para a lightness dada.
    let max_c = max_chroma_for_lightness(l);
    oklch_color(oklab::toe_inv(l), s * max_c, h)
}

fn max_chroma_for_lightness(l: f64) -> f64 {
    // Aproximação grosseira usada apenas no caminho okhsl.
    0.32 * (1.0 - (2.0 * l - 1.0).abs()).max(0.0).sqrt()
}

pub fn parse_color(value: &str) -> Result<Color, String> {
    let v = value.trim();
    if let Some(hex) = v.strip_prefix('#') {
        return parse_hex(hex).ok_or_else(|| format!("Invalid color value: {}", value));
    }
    let lower = v.to_lowercase();
    if let Some(inner) = lower
        .strip_prefix("oklch(")
        .and_then(|s| s.strip_suffix(')'))
    {
        let parts: Vec<&str> = inner.split_whitespace().collect();
        if parts.len() == 3 {
            let l = parse_percent_or_float(parts[0]);
            let c = parts[1].trim_end_matches('%').parse::<f64>().ok();
            let h = parts[2].trim_end_matches("deg").parse::<f64>().ok();
            if let (Some(l), Some(c), Some(h)) = (l, c, h) {
                return oklch_color(l, c, h);
            }
        }
        return Err(format!("Invalid color value: {}", value));
    }
    if let Some(inner) = lower
        .strip_prefix("okhsl(")
        .and_then(|s| s.strip_suffix(')'))
    {
        let parts: Vec<&str> = inner.split_whitespace().collect();
        if parts.len() == 3 {
            let h = parts[0].trim_end_matches("deg").parse::<f64>().ok();
            let s = parse_percent_or_float(parts[1]);
            let l = parse_percent_or_float(parts[2]);
            if let (Some(h), Some(s), Some(l)) = (h, s, l) {
                return okhsl_color(h, s, l);
            }
        }
        return Err(format!("Invalid color value: {}", value));
    }
    Err(format!("Invalid color value: {}", value))
}

fn parse_percent_or_float(s: &str) -> Option<f64> {
    if let Some(p) = s.strip_suffix('%') {
        p.parse::<f64>().ok().map(|x| x / 100.0)
    } else {
        s.parse::<f64>().ok()
    }
}

fn parse_hex(hex: &str) -> Option<Color> {
    let bytes = hex.as_bytes();
    let val = |s: &str| u8::from_str_radix(s, 16).ok();
    match bytes.len() {
        3 => {
            let r = val(&hex[0..1])? * 17;
            let g = val(&hex[1..2])? * 17;
            let b = val(&hex[2..3])? * 17;
            Some(Color::Rgb { r, g, b })
        }
        6 => {
            let r = val(&hex[0..2])?;
            let g = val(&hex[2..4])?;
            let b = val(&hex[4..6])?;
            Some(Color::Rgb { r, g, b })
        }
        _ => None,
    }
}

const BASIC_16: [[u8; 3]; 16] = [
    [0, 0, 0],
    [128, 0, 0],
    [0, 128, 0],
    [128, 128, 0],
    [0, 0, 128],
    [128, 0, 128],
    [0, 128, 128],
    [192, 192, 192],
    [128, 128, 128],
    [255, 0, 0],
    [0, 255, 0],
    [255, 255, 0],
    [0, 0, 255],
    [255, 0, 255],
    [0, 255, 255],
    [255, 255, 255],
];
const CUBE: [u8; 6] = [0, 95, 135, 175, 215, 255];

pub fn color_to_rgb(color: Color) -> [u8; 3] {
    match color {
        Color::Rgb { r, g, b } => [r, g, b],
        Color::Indexed(i) => {
            let i = i as usize;
            if i < 16 {
                BASIC_16[i]
            } else if i < 232 {
                let n = i - 16;
                [CUBE[n / 36], CUBE[(n / 6) % 6], CUBE[n % 6]]
            } else {
                let v = 8 + 10 * ((i - 232) as u8);
                [v, v, v]
            }
        }
        Color::Oklch { l, c, h } => oklab::oklab_to_rgb(oklch_to_lab(l, c, h)),
    }
}

pub fn oklch_to_lab(l: f64, c: f64, h_deg: f64) -> oklab::Lab {
    let hr = h_deg.to_radians();
    [l, c * hr.cos(), c * hr.sin()]
}

pub fn color_to_oklch(color: Color) -> (f64, f64, f64) {
    match color {
        Color::Oklch { l, c, h } => (l, c, h),
        _ => {
            let lab = oklab::rgb_to_oklab(color_to_rgb(color));
            let c = (lab[1] * lab[1] + lab[2] * lab[2]).sqrt();
            let mut h = lab[2].atan2(lab[1]).to_degrees();
            if h < 0.0 {
                h += 360.0;
            }
            (lab[0], c, h)
        }
    }
}

pub fn color_to_hex(color: Color) -> String {
    let [r, g, b] = color_to_rgb(color);
    format!("#{:02x}{:02x}{:02x}", r, g, b)
}

pub fn mix_colors(a: Color, b: Color, amount: f64, space: ColorMixSpace) -> Color {
    let t = amount.clamp(0.0, 1.0);
    match space {
        ColorMixSpace::Srgb => {
            let ca = color_to_rgb(a);
            let cb = color_to_rgb(b);
            let mix = |x: u8, y: u8| (x as f64 + (y as f64 - x as f64) * t).round() as u8;
            Color::Rgb {
                r: mix(ca[0], cb[0]),
                g: mix(ca[1], cb[1]),
                b: mix(ca[2], cb[2]),
            }
        }
        ColorMixSpace::Oklch => {
            let (la, ca, ha) = color_to_oklch(a);
            let (lb, cb, hb) = color_to_oklch(b);
            let dh = ((hb - ha + 540.0) % 360.0) - 180.0;
            // Lado acromático (c≈0) herda o hue do outro (regra do TS).
            let (ha2, hb2) = if ca < 1e-7 {
                (hb, hb)
            } else if cb < 1e-7 {
                (ha, ha)
            } else {
                (ha, ha + dh)
            };
            let _ = hb2;
            Color::Oklch {
                l: la + (lb - la) * t,
                c: ca + (cb - ca) * t,
                h: (ha2 + dh * t).rem_euclid(360.0),
            }
        }
    }
}

pub fn rgb_to_ansi256(r: u8, g: u8, b: u8) -> u8 {
    let nearest = |v: u8| -> usize {
        let mut best = 0usize;
        let mut best_d = u32::MAX;
        for (i, &c) in CUBE.iter().enumerate() {
            let d = (v as i32 - c as i32).unsigned_abs();
            if d < best_d {
                best_d = d;
                best = i;
            }
        }
        best
    };
    let (ri, gi, bi) = (nearest(r), nearest(g), nearest(b));
    let cube_idx = (16 + 36 * ri + 6 * gi + bi) as u8;
    let lum = 0.299 * r as f64 + 0.587 * g as f64 + 0.114 * b as f64;
    let gray_val = ((lum - 8.0) / 10.0).round().clamp(0.0, 23.0);
    let gray = 8.0 + 10.0 * gray_val;
    let spread = (r.max(g).max(b) as i32 - r.min(g).min(b) as i32).unsigned_abs();
    let dist = |cr: f64, cg: f64, cb: f64| -> f64 {
        (r as f64 - cr).powi(2) + (g as f64 - cg).powi(2) + (b as f64 - cb).powi(2)
    };
    let cube_dist = dist(CUBE[ri] as f64, CUBE[gi] as f64, CUBE[bi] as f64);
    let gray_dist = dist(gray, gray, gray);
    if spread < 10 && gray_dist < cube_dist {
        232 + gray_val as u8
    } else {
        cube_idx
    }
}

pub fn foreground_ansi(color: Color, mode: TerminalColorMode) -> String {
    match (color, mode) {
        (Color::Indexed(i), _) => format!("38;5;{}", i),
        (Color::Rgb { r, g, b }, TerminalColorMode::Truecolor) => format!("38;2;{};{};{}", r, g, b),
        (c, TerminalColorMode::Color256) => {
            let [r, g, b] = color_to_rgb(c);
            format!("38;5;{}", rgb_to_ansi256(r, g, b))
        }
        (Color::Oklch { .. }, TerminalColorMode::Truecolor) => {
            let [r, g, b] = color_to_rgb(color);
            format!("38;2;{};{};{}", r, g, b)
        }
    }
}

pub fn background_ansi(color: Color, mode: TerminalColorMode) -> String {
    let fg = foreground_ansi(color, mode);
    // 38 -> 48 mantendo o restante.
    format!("48{}", &fg[2..])
}

pub fn style_text_with_ansi(
    text: &str,
    fg_ansi: Option<&str>,
    bg_ansi: Option<&str>,
    attrs: &TextAttributes,
) -> String {
    let mut open = String::new();
    if let Some(f) = fg_ansi {
        open.push_str(&format!("\x1b[{}m", f));
    }
    if let Some(b) = bg_ansi {
        open.push_str(&format!("\x1b[{}m", b));
    }
    let mut codes: Vec<&str> = Vec::new();
    if attrs.bold {
        codes.push("1");
    }
    if attrs.dim {
        codes.push("2");
    }
    if attrs.italic {
        codes.push("3");
    }
    if attrs.underline {
        codes.push("4");
    }
    if attrs.inverse {
        codes.push("7");
    }
    if attrs.strikethrough {
        codes.push("9");
    }
    if !codes.is_empty() {
        open.push_str(&format!("\x1b[{}m", codes.join(";")));
    }
    let mut close = String::new();
    if fg_ansi.is_some() {
        close.push_str("\x1b[39m");
    }
    if bg_ansi.is_some() {
        close.push_str("\x1b[49m");
    }
    if attrs.bold || attrs.dim {
        close.push_str("\x1b[22m");
    }
    if attrs.italic {
        close.push_str("\x1b[23m");
    }
    if attrs.underline {
        close.push_str("\x1b[24m");
    }
    if attrs.inverse {
        close.push_str("\x1b[27m");
    }
    if attrs.strikethrough {
        close.push_str("\x1b[29m");
    }
    format!("{}{}{}", open, text, close)
}

pub fn style_text(text: &str, style: &TextStyle, mode: TerminalColorMode) -> String {
    let fg = style.fg.map(|c| foreground_ansi(c, mode));
    let bg = style.bg.map(|c| background_ansi(c, mode));
    let attrs = TextAttributes {
        bold: style.bold,
        dim: style.dim,
        italic: style.italic,
        underline: style.underline,
        inverse: style.inverse,
        strikethrough: style.strikethrough,
    };
    style_text_with_ansi(text, fg.as_deref(), bg.as_deref(), &attrs)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_and_hex() {
        let c = parse_color("#F2E4CB").unwrap();
        assert_eq!(color_to_rgb(c), [242, 228, 203]);
        assert_eq!(color_to_hex(c), "#f2e4cb");
        assert_eq!(
            parse_color("#abc").unwrap(),
            Color::Rgb {
                r: 170,
                g: 187,
                b: 204
            }
        );
        assert!(parse_color("banana").is_err());
    }

    #[test]
    fn ansi256_gray_vs_cube() {
        assert_eq!(rgb_to_ansi256(128, 128, 128), 244); // cinza 128 -> gray 128 (idx 244)
        assert_eq!(
            foreground_ansi(Color::Indexed(9), TerminalColorMode::Truecolor),
            "38;5;9"
        );
        assert_eq!(
            foreground_ansi(
                Color::Rgb { r: 255, g: 0, b: 0 },
                TerminalColorMode::Truecolor
            ),
            "38;2;255;0;0"
        );
    }

    #[test]
    fn mix_endpoints() {
        let a = Color::Rgb { r: 0, g: 0, b: 0 };
        let b = Color::Rgb {
            r: 255,
            g: 255,
            b: 255,
        };
        assert_eq!(mix_colors(a, b, 0.0, ColorMixSpace::Srgb), a);
        assert_eq!(mix_colors(a, b, 1.0, ColorMixSpace::Srgb), b);
    }
}
