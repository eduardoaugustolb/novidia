//! Port simplificado-fiel de `pi-tui/layout.ts` + `layout-node.ts` para a
//! árvore usada pelo app (`VStack[ScrollView, VStack[slot, composer, status]]`,
//! `Box` com bordas/insets): alocação de pilhas, pintura em buffer de linhas,
//! caixas de hit-testing e pintura de scrollbar.
//!
//! Ordem de pintura e recortes seguem o TS; efeitos/colisões de imagens Kitty
//! com overlays são tratados no alt-screen (strip), como no original.

use super::tui::{composite_tui_line, Component};
use super::utils;

#[derive(Debug, Clone)]
pub struct HitBox {
    pub id: usize,
    pub x: usize,
    pub y: usize,
    pub width: usize,
    pub height: usize,
    /// Para ScrollView: linha de conteúdo correspondente ao topo (mouse local).
    pub line_offset: usize,
}

#[derive(Debug, Clone)]
pub struct ScrollInfo {
    pub id: usize,
    pub x: usize,
    pub y: usize,
    pub width: usize,
    pub height: usize,
    pub content_height: usize,
    pub scroll_top: usize,
    pub column: usize,
    pub track_top: usize,
    pub track_height: usize,
    pub thumb_top: usize,
    pub thumb_height: usize,
    pub max_scroll_top: usize,
}

pub struct LayoutCtx {
    pub width: usize,
    pub height: usize,
    pub lines: Vec<String>,
    pub boxes: Vec<HitBox>,
    pub scroll_views: Vec<ScrollInfo>,
    pub primary_scroll_id: Option<usize>,
}

impl LayoutCtx {
    pub fn new(width: usize, height: usize) -> Self {
        Self {
            width,
            height,
            lines: vec![String::new(); height],
            boxes: Vec::new(),
            scroll_views: Vec::new(),
            primary_scroll_id: None,
        }
    }

    pub fn record_box(
        &mut self,
        id: usize,
        x: usize,
        y: usize,
        width: usize,
        height: usize,
        line_offset: usize,
    ) {
        self.boxes.push(HitBox {
            id,
            x,
            y,
            width,
            height,
            line_offset,
        });
    }

    pub fn paint_line(&mut self, x: usize, y: usize, line: &str) {
        if y >= self.height {
            return;
        }
        if x == 0 {
            // Linha cheia: atribuição direta preservando o que já foi pintado
            // apenas quando a base está vazia (fast-path do layout.ts).
            if self.lines[y].is_empty() {
                self.lines[y] = line.to_string();
                return;
            }
        }
        let base = self.lines[y].clone();
        self.lines[y] = composite_tui_line(&base, line, x, self.width);
    }

    pub fn set_line(&mut self, y: usize, line: String) {
        if y < self.height {
            self.lines[y] = line;
        }
    }

    pub fn paint_scrollbar(&mut self, info: &ScrollInfo, active: bool) {
        if info.track_height == 0 || info.width == 0 {
            return;
        }
        let thumb_char = if active { "█" } else { "┃" };
        for row in 0..info.track_height {
            let y = info.track_top + row;
            let ch = if row >= info.thumb_top && row < info.thumb_top + info.thumb_height {
                thumb_char
            } else {
                "│"
            };
            let base = self.lines.get(y).cloned().unwrap_or_default();
            let line = composite_tui_line(&base, ch, info.column, self.width);
            if y < self.lines.len() {
                self.lines[y] = line;
            }
        }
    }

    pub fn scroll_view_at(&self, x: usize, y: usize) -> Option<&ScrollInfo> {
        self.scroll_views
            .iter()
            .rev()
            .find(|s| x >= s.x && x < s.x + s.width && y >= s.y && y < s.y + s.height)
    }

    pub fn scroll_view_by_id(&self, id: usize) -> Option<&ScrollInfo> {
        self.scroll_views.iter().find(|s| s.id == id)
    }

    pub fn box_at(&self, x: usize, y: usize) -> Option<&HitBox> {
        self.boxes
            .iter()
            .rev()
            .find(|b| x >= b.x && x < b.x + b.width && y >= b.y && y < b.y + b.height)
    }

    pub fn boxes_at(&self, x: usize, y: usize) -> Vec<HitBox> {
        self.boxes
            .iter()
            .rev()
            .filter(|b| x >= b.x && x < b.x + b.width && y >= b.y && y < b.y + b.height)
            .cloned()
            .collect()
    }
}

pub fn scrollbar_geometry(
    viewport_height: usize,
    content_height: usize,
    scroll_top: usize,
) -> (usize, usize, usize) {
    // (thumb_top relativo ao track, thumb_height, max_scroll_top)
    let track = viewport_height;
    let max_scroll_top = content_height.saturating_sub(viewport_height);
    if track == 0 || content_height == 0 {
        return (0, 0, max_scroll_top);
    }
    let thumb_height = ((track * track) / content_height).max((2usize).min(track));
    let thumb_height = thumb_height.min(track);
    let max_thumb_offset = track - thumb_height;
    let thumb_top = (scroll_top * max_thumb_offset)
        .checked_div(max_scroll_top)
        .unwrap_or(0);
    (thumb_top, thumb_height, max_scroll_top)
}

// ---------------------------------------------------------------------------
// Alocação de pilhas (stack.ts allocateStackSizes)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
pub struct StackEntryInfo {
    pub basis: Option<usize>,
    pub grow: f64,
    pub shrink: f64,
    pub min_size: usize,
    pub max_size: usize,
    pub intrinsic: usize,
}

impl StackEntryInfo {
    pub fn new(intrinsic: usize) -> Self {
        Self {
            basis: None,
            grow: 0.0,
            shrink: 1.0,
            min_size: 0,
            max_size: usize::MAX,
            intrinsic,
        }
    }
}

fn clamp_size(v: usize, min: usize, max: usize) -> usize {
    v.clamp(min, max.max(min))
}

pub fn allocate_stack_sizes(
    entries: &[StackEntryInfo],
    available: Option<usize>,
    gap: usize,
) -> Vec<usize> {
    if entries.is_empty() {
        return vec![];
    }
    let mut sizes: Vec<usize> = entries
        .iter()
        .map(|e| clamp_size(e.basis.unwrap_or(e.intrinsic), e.min_size, e.max_size))
        .collect();
    let Some(avail) = available else {
        return sizes;
    };
    let gaps = gap * entries.len().saturating_sub(1);
    for _ in 0..1000 {
        let total: usize = sizes.iter().sum::<usize>() + gaps;
        if total == avail {
            break;
        }
        if total < avail {
            let deficit = avail - total;
            let candidates: Vec<usize> = entries
                .iter()
                .enumerate()
                .filter(|(i, e)| e.grow > 0.0 && sizes[*i] < e.max_size)
                .map(|(i, _)| i)
                .collect();
            if candidates.is_empty() {
                break;
            }
            let sum_w: f64 = candidates.iter().map(|&i| entries[i].grow).sum();
            let mut moved = 0usize;
            for &i in &candidates {
                let share = ((deficit as f64 * entries[i].grow / sum_w).floor() as usize).max(1);
                let add = share.min(entries[i].max_size - sizes[i]);
                sizes[i] += add;
                moved += add;
            }
            if moved == 0 {
                break;
            }
        } else {
            let excess = total - avail;
            let candidates: Vec<usize> = entries
                .iter()
                .enumerate()
                .filter(|(i, _)| sizes[*i] > entries[*i].min_size)
                .map(|(i, _)| i)
                .collect();
            if candidates.is_empty() {
                break;
            }
            let weights: Vec<f64> = candidates
                .iter()
                .map(|&i| entries[i].shrink * sizes[i] as f64)
                .collect();
            let sum_w: f64 = weights.iter().sum::<f64>().max(1e-9);
            let mut moved = 0usize;
            for (k, &i) in candidates.iter().enumerate() {
                let share = ((excess as f64 * weights[k] / sum_w).floor() as usize).max(1);
                let sub = share.min(sizes[i] - entries[i].min_size);
                sizes[i] -= sub;
                moved += sub;
            }
            if moved == 0 {
                break;
            }
        }
    }
    sizes
}

/// Renderiza o frame completo de uma raiz de layout (TS `renderLayoutFrame`).
pub fn render_layout_frame(root: &mut dyn Component, width: usize, height: usize) -> LayoutCtx {
    let mut ctx = LayoutCtx::new(width.max(1), height.max(1));
    root.paint_layout(&mut ctx, 0, 0, width.max(1), height.max(1));
    // Linhas pintadas podem exceder a largura em grafemas ANSI: trunca como
    // o painter do TS (slice por coluna) preservando códigos.
    for line in &mut ctx.lines {
        if utils::visible_width(line) > width.max(1) {
            *line = utils::slice_by_column(line, 0, width.max(1), false);
        }
    }
    ctx
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn allocate_grow_and_shrink() {
        let entries = vec![
            StackEntryInfo {
                basis: Some(0),
                grow: 1.0,
                shrink: 1.0,
                min_size: 1,
                max_size: usize::MAX,
                intrinsic: 50,
            },
            StackEntryInfo {
                basis: None,
                grow: 0.0,
                shrink: 1.0,
                min_size: 1,
                max_size: usize::MAX,
                intrinsic: 5,
            },
        ];
        assert_eq!(allocate_stack_sizes(&entries, Some(30), 0), vec![25, 5]);
        // Shrink parte de basis/intrínseco clampado ([1,5]) como no TS.
        assert_eq!(allocate_stack_sizes(&entries, Some(4), 0), vec![1, 3]);
        assert_eq!(allocate_stack_sizes(&entries, None, 0), vec![1, 5]); // basis 0 clampado ao minSize 1
    }

    #[test]
    fn scrollbar_math() {
        let (top, h, max) = scrollbar_geometry(20, 100, 40);
        assert_eq!(max, 80);
        assert_eq!(h, 4); // max(2, 400/100)
        assert_eq!(top, 8); // 40 * (20-4) / 80
    }
}
