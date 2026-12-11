//! Port de `components/image.ts`.

use super::ThemeFn;
use crate::pi_tui::terminal_image;
use crate::pi_tui::tui::Component;
use crate::pi_tui::utils;
use std::collections::HashMap;
use std::sync::Mutex;

pub type ImageTranscoder =
    std::sync::Arc<dyn Fn(&str, &str) -> Option<(String, String)> + Send + Sync>;

static TRANSCODER: Mutex<Option<ImageTranscoder>> = Mutex::new(None);
static TRANSCODE_CACHE: Mutex<Option<HashMap<String, (String, String)>>> = Mutex::new(None);

pub fn set_image_transcoder(transcoder: Option<ImageTranscoder>) {
    *TRANSCODER.lock().unwrap() = transcoder;
}

#[derive(Clone)]
pub struct ImageTheme {
    pub fallback_color: ThemeFn,
}

#[derive(Debug, Clone, Default)]
pub struct ImageOptions {
    pub max_width_cells: Option<usize>,
    pub max_height_cells: Option<usize>,
    pub filename: Option<String>,
    pub image_id: Option<u32>,
}

pub struct Image {
    base64: String,
    mime: String,
    theme: ImageTheme,
    options: ImageOptions,
    dimensions: (u32, u32),
    image_id: u32,
    cache: Option<(usize, Vec<String>)>,
}

const DEFAULT_CELL_W: u32 = 9;

fn decode_base64(s: &str) -> Vec<u8> {
    // Decodificação mínima para dimensões (primeiros bytes bastam, mas o
    // header pode estar longe; decodifica o payload inteiro).
    let mut vals: Vec<u8> = Vec::with_capacity(s.len() * 3 / 4);
    let mut acc: u32 = 0;
    let mut nbits = 0;
    for c in s.bytes() {
        if c == b'=' {
            // fim do padding: lança os bits restantes válidos
            break;
        }
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            b'\n' | b'\r' | b' ' => continue,
            _ => continue,
        };
        acc = (acc << 6) | v as u32;
        nbits += 6;
        if nbits >= 8 {
            nbits -= 8;
            vals.push((acc >> nbits) as u8);
        }
    }
    let _ = &mut vals;
    vals
}

impl Image {
    pub fn new(
        base64: &str,
        mime: &str,
        theme: ImageTheme,
        options: ImageOptions,
        dimensions: Option<(u32, u32)>,
    ) -> Self {
        let dims = dimensions.unwrap_or_else(|| {
            let bytes = decode_base64(base64);
            terminal_image::get_image_dimensions(&bytes, mime).unwrap_or((800, 600))
        });
        let image_id = options
            .image_id
            .unwrap_or_else(terminal_image::allocate_image_id);
        Self {
            base64: base64.to_string(),
            mime: mime.to_string(),
            theme,
            options,
            dimensions: dims,
            image_id,
            cache: None,
        }
    }

    pub fn get_image_id(&self) -> u32 {
        self.image_id
    }

    fn fallback_lines(&self, width: usize) -> Vec<String> {
        let text = terminal_image::image_fallback(
            self.options.filename.as_deref(),
            &self.mime,
            self.dimensions,
        );
        let colored = (self.theme.fallback_color)(&text);
        vec![utils::truncate_to_width(&colored, width, "...", false)]
    }

    fn transcoded(&self) -> Option<(String, String)> {
        let transcoder = TRANSCODER.lock().unwrap().clone()?;
        let key = self.base64.clone();
        {
            let cache = TRANSCODE_CACHE.lock().unwrap();
            if let Some(map) = &*cache {
                if let Some(hit) = map.get(&key) {
                    return Some(hit.clone());
                }
            }
        }
        let result = transcoder(&self.base64, &self.mime)?;
        let mut guard = TRANSCODE_CACHE.lock().unwrap();
        if guard.is_none() {
            *guard = Some(HashMap::new());
        }
        let map = guard.as_mut().unwrap();
        if map.len() >= 32 {
            if let Some(first) = map.keys().next().cloned() {
                map.remove(&first);
            }
        }
        map.insert(key, result.clone());
        Some(result)
    }
}

impl Component for Image {
    fn render(&mut self, width: usize) -> Vec<String> {
        if let Some((cached_width, lines)) = &self.cache {
            if *cached_width == width {
                return lines.clone();
            }
        }
        let lines = self.render_inner(width);
        self.cache = Some((width, lines.clone()));
        lines
    }

    fn invalidate(&mut self) {
        self.cache = None;
    }
}

impl Image {
    fn render_inner(&mut self, width: usize) -> Vec<String> {
        if self.base64.trim().is_empty() {
            return self.fallback_lines(width);
        }
        let caps = terminal_image::get_capabilities();
        let Some(protocol) = caps.images else {
            return self.fallback_lines(width);
        };
        let max_width = (width.saturating_sub(2))
            .min(self.options.max_width_cells.unwrap_or(60))
            .max(1);
        let (cell_w, cell_h) = terminal_image::get_cell_dimensions();
        let (cols, rows) = match self.options.max_height_cells {
            Some(max_h) => terminal_image::calculate_image_cell_size(
                self.dimensions.0,
                self.dimensions.1,
                max_width,
                max_h.max(1),
                cell_w.max(DEFAULT_CELL_W.min(1)),
                cell_h,
            ),
            None => {
                let rows = terminal_image::calculate_image_rows(
                    max_width,
                    self.dimensions,
                    cell_w,
                    cell_h,
                );
                (max_width, rows)
            }
        };

        match protocol {
            terminal_image::ImageProtocol::Kitty => {
                let (payload, mime) = if self.mime == "image/png" {
                    (self.base64.clone(), self.mime.clone())
                } else {
                    match self.transcoded() {
                        Some(t) => t,
                        None => return self.fallback_lines(width),
                    }
                };
                if mime != "image/png" {
                    return self.fallback_lines(width);
                }
                terminal_image::register_kitty_image(self.image_id, cols, rows);
                let seq = terminal_image::encode_kitty(
                    &payload,
                    Some(cols),
                    Some(rows),
                    Some(self.image_id),
                    false,
                );
                let mut lines = vec![seq];
                for _ in 1..rows.max(1) {
                    lines.push(String::new());
                }
                lines
            }
            terminal_image::ImageProtocol::Iterm2 => {
                let size = decode_base64(&self.base64).len();
                let seq = terminal_image::encode_iterm2(
                    &self.base64,
                    size,
                    Some(cols),
                    Some(rows),
                    self.options.filename.as_deref(),
                    false,
                );
                let mut lines: Vec<String> =
                    (0..rows.saturating_sub(1)).map(|_| String::new()).collect();
                let last = if rows > 1 {
                    format!("\x1b[{}A{}", rows - 1, seq)
                } else {
                    seq
                };
                lines.push(last);
                lines
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::rc::Rc;

    #[test]
    fn fallback_without_capabilities() {
        terminal_image::set_capabilities(terminal_image::TerminalCapabilities::default());
        let mut img = Image::new(
            "AAAA",
            "image/png",
            ImageTheme {
                fallback_color: Rc::new(|s: &str| s.to_string()),
            },
            ImageOptions {
                filename: Some("shot.png".into()),
                ..Default::default()
            },
            Some((10, 20)),
        );
        let lines = img.render(40);
        assert!(
            lines[0].contains("[Image: shot.png [image/png] 10x20]"),
            "{lines:?}"
        );
        terminal_image::reset_capabilities_cache();
    }
}
