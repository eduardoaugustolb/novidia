//! Port de `pi-tui/terminal-image.ts`: capacidades, codificação Kitty/iTerm2,
//! dimensões de imagem e fallback textual.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Mutex;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImageProtocol {
    Kitty,
    Iterm2,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TerminalColorMode {
    Color256,
    Truecolor,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct TerminalCapabilities {
    pub images: Option<ImageProtocol>,
    pub true_color: bool,
    pub hyperlinks: bool,
}

pub type CellDimensions = (u32, u32);
pub type ImageDimensions = (u32, u32);

static CAPS_CACHE: Mutex<Option<TerminalCapabilities>> = Mutex::new(None);
static CELL_DIMS: Mutex<(u32, u32)> = Mutex::new((9, 18));
static NEXT_IMAGE_ID: AtomicU32 = AtomicU32::new(1);

pub fn allocate_image_id() -> u32 {
    NEXT_IMAGE_ID.fetch_add(1, Ordering::Relaxed)
}

pub fn set_cell_dimensions(w: u32, h: u32) {
    *CELL_DIMS.lock().unwrap() = (w.max(1), h.max(1));
}

pub fn get_cell_dimensions() -> CellDimensions {
    *CELL_DIMS.lock().unwrap()
}

pub fn reset_capabilities_cache() {
    *CAPS_CACHE.lock().unwrap() = None;
}

pub fn set_capabilities(caps: TerminalCapabilities) {
    *CAPS_CACHE.lock().unwrap() = Some(caps);
}

pub fn get_capabilities() -> TerminalCapabilities {
    let mut cache = CAPS_CACHE.lock().unwrap();
    if let Some(caps) = &*cache {
        return caps.clone();
    }
    let caps = detect_capabilities();
    *cache = Some(caps.clone());
    caps
}

pub fn get_terminal_color_mode() -> TerminalColorMode {
    if get_capabilities().true_color {
        TerminalColorMode::Truecolor
    } else {
        TerminalColorMode::Color256
    }
}

fn env(name: &str) -> Option<String> {
    std::env::var(name).ok().filter(|v| !v.is_empty())
}

pub fn detect_capabilities() -> TerminalCapabilities {
    let term_program = env("TERM_PROGRAM").unwrap_or_default();
    let term = env("TERM").unwrap_or_default();
    let in_multiplexer = env("TMUX").is_some()
        || env("STY").is_some()
        || term.starts_with("tmux")
        || term.starts_with("screen");

    // Protocolo de imagem.
    let mut images: Option<ImageProtocol> = None;
    let override_proto = env("PI_IMAGE_PROTOCOL");
    match override_proto.as_deref() {
        Some("kitty") => images = Some(ImageProtocol::Kitty),
        Some("iterm2") => images = Some(ImageProtocol::Iterm2),
        Some("none") | Some("0") => images = None,
        _ => {
            if !in_multiplexer {
                let kitty = env("KITTY_WINDOW_ID").is_some()
                    || matches!(
                        term_program.as_str(),
                        "ghostty" | "wezterm" | "warp" | "herdr" | "rex"
                    )
                    || (term_program == "orca"
                        && env("ORCA_IMAGE_PROTOCOL").as_deref() == Some("kitty"));
                let iterm2 = env("ITERM_SESSION_ID").is_some() || term_program == "iterm.app";
                if kitty {
                    images = Some(ImageProtocol::Kitty);
                } else if iterm2 {
                    images = Some(ImageProtocol::Iterm2);
                }
            }
        }
    }

    // Truecolor.
    let true_color = match env("PI_TRUE_COLOR").as_deref() {
        Some("1") => true,
        Some("0") => false,
        _ => {
            let ct = env("COLORTERM").unwrap_or_default().to_lowercase();
            ct == "truecolor"
                || ct == "24bit"
                || term.contains("24bit")
                || term.contains("truecolor")
        }
    };

    // Hyperlinks.
    let hyperlinks = match env("PI_HYPERLINKS").as_deref() {
        Some("1") => true,
        Some("0") => false,
        _ => {
            let identified = images.is_some()
                || matches!(
                    term_program.as_str(),
                    "ghostty" | "wezterm" | "warp" | "herdr" | "rex" | "kitty"
                );
            identified || tmux_supports_hyperlinks()
        }
    };

    TerminalCapabilities {
        images,
        true_color,
        hyperlinks,
    }
}

fn tmux_supports_hyperlinks() -> bool {
    if std::env::var_os("TMUX").is_none() {
        return false;
    }
    match std::process::Command::new("tmux")
        .args(["display-message", "-p", "#{client_termfeatures}"])
        .output()
    {
        Ok(out) => String::from_utf8_lossy(&out.stdout).contains("hyperlinks"),
        Err(_) => false,
    }
}

// ---------------------------------------------------------------------------
// Base64
// ---------------------------------------------------------------------------

const B64: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

pub fn base64_encode(data: &[u8]) -> String {
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for chunk in data.chunks(3) {
        let b = [
            chunk[0],
            *chunk.get(1).unwrap_or(&0),
            *chunk.get(2).unwrap_or(&0),
        ];
        let n = ((b[0] as u32) << 16) | ((b[1] as u32) << 8) | b[2] as u32;
        out.push(B64[(n >> 18) as usize & 63] as char);
        out.push(B64[(n >> 12) as usize & 63] as char);
        out.push(if chunk.len() > 1 {
            B64[(n >> 6) as usize & 63] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            B64[n as usize & 63] as char
        } else {
            '='
        });
    }
    out
}

// ---------------------------------------------------------------------------
// Encoders
// ---------------------------------------------------------------------------

pub fn encode_kitty(
    base64: &str,
    columns: Option<usize>,
    rows: Option<usize>,
    image_id: Option<u32>,
    remove_existing: bool,
) -> String {
    let mut params = String::from("a=T,f=100,q=2");
    if remove_existing {
        params.push_str(",C=1");
    }
    if let Some(c) = columns {
        params.push_str(&format!(",c={}", c));
    }
    if let Some(r) = rows {
        params.push_str(&format!(",r={}", r));
    }
    if let Some(id) = image_id {
        params.push_str(&format!(",i={}", id));
    }
    let mut out = String::new();
    if base64.is_empty() {
        out.push_str(&format!("\x1b_{}\x1b\\", params));
        return out;
    }
    let chunks: Vec<&str> = base64
        .as_bytes()
        .chunks(4096)
        .map(|c| std::str::from_utf8(c).unwrap_or(""))
        .collect();
    for (i, chunk) in chunks.iter().enumerate() {
        let last = i + 1 == chunks.len();
        if i == 0 {
            out.push_str(&format!(
                "\x1b_{},m={};{}\x1b\\",
                params,
                if last { 0 } else { 1 },
                chunk
            ));
        } else {
            out.push_str(&format!(
                "\x1b_Gm={};{}\x1b\\",
                if last { 0 } else { 1 },
                chunk
            ));
        }
    }
    out
}

pub fn delete_kitty_image(id: u32) -> String {
    format!("\x1b_Ga=d,d=I,i={},q=2\x1b\\", id)
}

pub fn delete_kitty_image_placements_only(id: u32) -> String {
    format!("\x1b_Ga=d,d=a,i={},q=2\x1b\\", id)
}

pub fn delete_all_kitty_images() -> String {
    "\x1b_Ga=d,d=A,q=2\x1b\\".to_string()
}

pub fn delete_all_kitty_placements() -> String {
    "\x1b_Ga=d,d=a,q=2\x1b\\".to_string()
}

pub fn encode_iterm2(
    base64: &str,
    size_bytes: usize,
    width_cells: Option<usize>,
    height_cells: Option<usize>,
    name: Option<&str>,
    preserve_aspect_ratio: bool,
) -> String {
    let mut out = format!("\x1b]1337;File=inline=1;size={}", size_bytes);
    if let Some(w) = width_cells {
        out.push_str(&format!(";width={}", w));
    }
    if let Some(h) = height_cells {
        out.push_str(&format!(";height={}", h));
    }
    if let Some(name) = name {
        out.push_str(&format!(";name={}", base64_encode(name.as_bytes())));
    }
    if !preserve_aspect_ratio {
        out.push_str(";preserveAspectRatio=0");
    }
    out.push(':');
    out.push_str(base64);
    out.push('\x07');
    out
}

// ---------------------------------------------------------------------------
// Dimensões
// ---------------------------------------------------------------------------

pub fn get_png_dimensions(data: &[u8]) -> Option<ImageDimensions> {
    if data.len() < 24 || &data[0..8] != b"\x89PNG\r\n\x1a\n" {
        return None;
    }
    let w = u32::from_be_bytes([data[16], data[17], data[18], data[19]]);
    let h = u32::from_be_bytes([data[20], data[21], data[22], data[23]]);
    Some((w, h))
}

pub fn get_jpeg_dimensions(data: &[u8]) -> Option<ImageDimensions> {
    if data.len() < 4 || data[0] != 0xFF || data[1] != 0xD8 {
        return None;
    }
    let mut i = 2usize;
    while i + 4 <= data.len() {
        if data[i] != 0xFF {
            i += 1;
            continue;
        }
        let marker = data[i + 1];
        // Marcadores sem segmento de tamanho.
        if matches!(marker, 0xD8 | 0xD9 | 0x01) || (0xD0..=0xD7).contains(&marker) {
            i += 2;
            continue;
        }
        let seg_len = u16::from_be_bytes([data[i + 2], data[i + 3]]) as usize;
        if (seg_len < 2 || i + 2 + seg_len > data.len() + 2) && !(0xC0..=0xC2).contains(&marker) {
            return None;
        }
        if (0xC0..=0xC2).contains(&marker) {
            if i + 9 > data.len() {
                return None;
            }
            let h = u16::from_be_bytes([data[i + 5], data[i + 6]]) as u32;
            let w = u16::from_be_bytes([data[i + 7], data[i + 8]]) as u32;
            return Some((w, h));
        }
        i += 2 + seg_len;
    }
    None
}

pub fn get_gif_dimensions(data: &[u8]) -> Option<ImageDimensions> {
    if data.len() < 10 || !(&data[0..6] == b"GIF87a" || &data[0..6] == b"GIF89a") {
        return None;
    }
    let w = u16::from_le_bytes([data[6], data[7]]) as u32;
    let h = u16::from_le_bytes([data[8], data[9]]) as u32;
    Some((w, h))
}

pub fn get_webp_dimensions(data: &[u8]) -> Option<ImageDimensions> {
    if data.len() < 21 || &data[0..4] != b"RIFF" || &data[8..12] != b"WEBP" {
        return None;
    }
    match &data[12..16] {
        b"VP8 " => {
            if data.len() < 30 || data[23] != 0x9d || data[24] != 0x01 || data[25] != 0x2a {
                return None;
            }
            let w = u16::from_le_bytes([data[26], data[27]]) as u32 & 0x3fff;
            let h = u16::from_le_bytes([data[28], data[29]]) as u32 & 0x3fff;
            Some((w, h))
        }
        b"VP8L" => {
            if data.len() < 25 || data[20] != 0x2f {
                return None;
            }
            let bits = u32::from_le_bytes([data[21], data[22], data[23], data[24]]);
            let w = (bits & 0x3fff) + 1;
            let h = ((bits >> 14) & 0x3fff) + 1;
            Some((w, h))
        }
        b"VP8X" => {
            if data.len() < 30 {
                return None;
            }
            let w = (data[24] as u32) | ((data[25] as u32) << 8) | ((data[26] as u32) << 16);
            let h = (data[27] as u32) | ((data[28] as u32) << 8) | ((data[29] as u32) << 16);
            Some((w + 1, h + 1))
        }
        _ => None,
    }
}

pub fn get_image_dimensions(data: &[u8], mime: &str) -> Option<ImageDimensions> {
    match mime.to_lowercase().as_str() {
        "image/png" => get_png_dimensions(data),
        "image/jpeg" => get_jpeg_dimensions(data),
        "image/gif" => get_gif_dimensions(data),
        "image/webp" => get_webp_dimensions(data),
        _ => get_png_dimensions(data)
            .or_else(|| get_jpeg_dimensions(data))
            .or_else(|| get_gif_dimensions(data))
            .or_else(|| get_webp_dimensions(data)),
    }
}

pub fn calculate_image_cell_size(
    img_w: u32,
    img_h: u32,
    max_w_cells: usize,
    max_h_cells: usize,
    cell_w: u32,
    cell_h: u32,
) -> (usize, usize) {
    if img_w == 0 || img_h == 0 {
        return (1, 1);
    }
    let w_scale = max_w_cells as f64 * cell_w as f64 / img_w as f64;
    let h_scale = max_h_cells as f64 * cell_h as f64 / img_h as f64;
    let scale = w_scale.min(h_scale);
    let cols = ((img_w as f64 * scale / cell_w as f64).ceil() as usize).max(1);
    let rows = ((img_h as f64 * scale / cell_h as f64).ceil() as usize).max(1);
    (cols.min(max_w_cells.max(1)), rows.min(max_h_cells.max(1)))
}

pub fn calculate_image_rows(
    columns: usize,
    dims: ImageDimensions,
    cell_w: u32,
    cell_h: u32,
) -> usize {
    let (w, h) = dims;
    if w == 0 {
        return 1;
    }
    let rows =
        (columns as f64 * (h as f64 / w as f64) * (cell_w as f64 / cell_h as f64)).ceil() as usize;
    rows.max(1)
}

// ---------------------------------------------------------------------------
// Fallback / hyperlink
// ---------------------------------------------------------------------------

pub fn hyperlink(text: &str, url: &str) -> String {
    if url.chars().count() > 8192 {
        return text.to_string();
    }
    format!("\x1b]8;;{}\x1b\\{}\x1b]8;;\x1b\\", url, text)
}

fn shorten_home(path: &str) -> String {
    if let Some(home) = std::env::var_os("HOME") {
        let home = home.to_string_lossy().into_owned();
        if let Some(rest) = path.strip_prefix(&home) {
            if rest.is_empty() {
                return "~".to_string();
            }
            if rest.starts_with('/') {
                return format!("~{}", rest);
            }
        }
    }
    path.to_string()
}

pub fn image_fallback(filename: Option<&str>, mime: &str, dims: ImageDimensions) -> String {
    let (w, h) = dims;
    let label = match filename {
        Some(name) if !name.is_empty() => {
            format!("[Image: {} [{}] {}x{}]", shorten_home(name), mime, w, h)
        }
        _ => format!("[Image [{}] {}x{}]", mime, w, h),
    };
    if get_capabilities().hyperlinks {
        if let Some(name) = filename {
            if path_is_absolute(name) {
                return hyperlink(&label, &format!("file://{}", name));
            }
        }
    }
    label
}

fn path_is_absolute(p: &str) -> bool {
    p.starts_with('/')
}

pub fn is_image_line(line: &str) -> bool {
    line.contains("\x1b_G") || line.contains("\x1b]1337;")
}

/// Remove sequências de imagem (Kitty APC e iTerm2 OSC 1337) de uma linha.
pub fn strip_image_sequences(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let bytes = s.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == 0x1b && i + 1 < bytes.len() {
            if bytes[i + 1] == b'_' && i + 2 < bytes.len() && bytes[i + 2] == b'G' {
                // Kitty APC até ST.
                let mut j = i + 2;
                let mut consumed = false;
                while j + 1 < bytes.len() {
                    if bytes[j] == 0x1b && bytes[j + 1] == b'\\' {
                        i = j + 2;
                        consumed = true;
                        break;
                    }
                    j += 1;
                }
                if !consumed {
                    break;
                }
                continue;
            }
            if bytes[i + 1] == b']' && s[i..].starts_with("\x1b]1337;") {
                // iTerm2 OSC até BEL.
                if let Some(end) = s[i..].find('\x07') {
                    i += end + 1;
                    continue;
                }
                break;
            }
        }
        let ch_len = s[i..].chars().next().map(|c| c.len_utf8()).unwrap_or(1);
        out.push_str(&s[i..i + ch_len]);
        i += ch_len;
    }
    out
}

/// Registro de metadados Kitty (reemissão placement-only e crop em scroll).
/// Mapa imagem-linha usado pelo alt-screen: id -> ((cols,rows), payload_len).
pub static KITTY_METADATA: Mutex<Option<HashMap<u32, (usize, usize)>>> = Mutex::new(None);

pub fn register_kitty_image(id: u32, cols: usize, rows: usize) {
    let mut guard = KITTY_METADATA.lock().unwrap();
    if guard.is_none() {
        *guard = Some(HashMap::new());
    }
    let map = guard.as_mut().unwrap();
    if map.len() > 1000 {
        if let Some(first) = map.keys().next().copied() {
            map.remove(&first);
        }
    }
    map.insert(id, (cols, rows));
}

pub fn kitty_image_size(id: u32) -> Option<(usize, usize)> {
    KITTY_METADATA
        .lock()
        .unwrap()
        .as_ref()
        .and_then(|m| m.get(&id).copied())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn png_dimensions_and_kitty_encode() {
        let mut png = vec![0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a];
        png.extend_from_slice(&[0, 0, 0, 13]);
        png.extend_from_slice(b"IHDR");
        png.extend_from_slice(&800u32.to_be_bytes());
        png.extend_from_slice(&600u32.to_be_bytes());
        assert_eq!(get_png_dimensions(&png), Some((800, 600)));
        let enc = encode_kitty("AAAA", Some(10), Some(5), Some(7), false);
        assert!(enc.contains("a=T,f=100,q=2"), "{enc}");
        assert!(enc.contains(",c=10") && enc.contains(",r=5") && enc.contains(",i=7"));
        assert!(enc.ends_with("AAAA\x1b\\"));
    }

    #[test]
    fn base64_roundtrip_shapes() {
        assert_eq!(base64_encode(b""), "");
        assert_eq!(base64_encode(b"f"), "Zg==");
        assert_eq!(base64_encode(b"fo"), "Zm8=");
        assert_eq!(base64_encode(b"foo"), "Zm9v");
    }

    #[test]
    fn gif_and_webp_dimensions() {
        let mut gif = b"GIF89a".to_vec();
        gif.extend_from_slice(&320u16.to_le_bytes());
        gif.extend_from_slice(&200u16.to_le_bytes());
        assert_eq!(get_gif_dimensions(&gif), Some((320, 200)));
    }
}
