//! Ícones vetoriais e medidores gráficos desenhados nativamente via `gpui::canvas`
//! e `PathBuilder`, sem dependência de glifos Unicode ou assets externos.

use std::time::Duration;

use gpui::prelude::*;
use gpui::{
    Animation, AnimationExt, Bounds, Div, PathBuilder, Pixels, Point, Rgba, SharedString, canvas,
    div, point, px,
};

use crate::ui::motion::DURATION_WAVE;

/// Proporções relativas das 5 barras do equalizador vertical.
const EQUALIZER_BASE_RATIOS: [f32; 5] = [0.28, 0.62, 1.0, 0.56, 0.34];

/// Conjunto de ícones vetoriais do aplicativo (`viewBox` normalizado 16×16).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum IconKind {
    Plus,
    Chat,
    Layers,
    Gear,
    Puzzle,
    Search,
    Bolt,
    Branch,
    InfoHex,
    Folder,
    Terminal,
    Edit,
    Target,
    /// Menu de opções (três pontos).
    Ellipsis,
    /// Fixar conversa.
    Pin,
    /// Arquivar conversa.
    Archive,
    /// Excluir.
    Trash,
    Send,
    Stop,
    ChevronDown,
    ChevronRight,
    SidebarToggle,
    ArrowDown,
    Close,
}

/// Mapeia coordenadas normalizadas `0..16` para o retângulo `bounds`.
fn pt(bounds: Bounds<Pixels>, x: f32, y: f32) -> Point<Pixels> {
    let sx = bounds.size.width / 16.0;
    let sy = bounds.size.height / 16.0;
    point(bounds.origin.x + sx * x, bounds.origin.y + sy * y)
}

/// Adiciona uma polilinha aberta ou fechada ao `PathBuilder`.
fn add_polyline(
    builder: &mut PathBuilder,
    bounds: Bounds<Pixels>,
    points: &[(f32, f32)],
    closed: bool,
) {
    let Some((first, rest)) = points.split_first() else {
        return;
    };
    builder.move_to(pt(bounds, first.0, first.1));
    for (x, y) in rest {
        builder.line_to(pt(bounds, *x, *y));
    }
    if closed {
        builder.close();
    }
}

/// Adiciona um círculo aproximado por 4 curvas Bézier cúbicas.
fn add_circle(builder: &mut PathBuilder, bounds: Bounds<Pixels>, cx: f32, cy: f32, r: f32) {
    let k = 0.552_284_8 * r;
    builder.move_to(pt(bounds, cx, cy - r));
    builder.cubic_bezier_to(
        pt(bounds, cx + r, cy),
        pt(bounds, cx + k, cy - r),
        pt(bounds, cx + r, cy - k),
    );
    builder.cubic_bezier_to(
        pt(bounds, cx, cy + r),
        pt(bounds, cx + r, cy + k),
        pt(bounds, cx + k, cy + r),
    );
    builder.cubic_bezier_to(
        pt(bounds, cx - r, cy),
        pt(bounds, cx - k, cy + r),
        pt(bounds, cx - r, cy + k),
    );
    builder.cubic_bezier_to(
        pt(bounds, cx, cy - r),
        pt(bounds, cx - r, cy - k),
        pt(bounds, cx - k, cy - r),
    );
    builder.close();
}

/// Calcula a posição normalizada `(x, y)` de um ponto do spinner radial de 8 pontos.
pub fn radial_dot_position(index: usize, count: usize, radius: f32, center: f32) -> (f32, f32) {
    let angle =
        (index as f32 / count.max(1) as f32) * std::f32::consts::TAU - std::f32::consts::FRAC_PI_2;
    (center + radius * angle.cos(), center + radius * angle.sin())
}

/// Renderiza um ícone vetorial minimalista em tamanho quadrado `size` e cor `color`.
pub fn icon(kind: IconKind, size: f32, color: Rgba) -> impl IntoElement {
    let stroke_w = (size * 0.085).clamp(1.1, 1.8);
    canvas(
        move |_bounds, _window, _cx| (),
        move |bounds, _, window, _cx| match kind {
            IconKind::Plus => {
                let mut p = PathBuilder::stroke(px(stroke_w));
                add_polyline(&mut p, bounds, &[(8.0, 3.0), (8.0, 13.0)], false);
                add_polyline(&mut p, bounds, &[(3.0, 8.0), (13.0, 8.0)], false);
                if let Ok(path) = p.build() {
                    window.paint_path(path, color);
                }
            }
            IconKind::Chat => {
                let mut p = PathBuilder::stroke(px(stroke_w));
                p.move_to(pt(bounds, 8.0, 2.3));
                p.cubic_bezier_to(
                    pt(bounds, 13.8, 7.6),
                    pt(bounds, 12.2, 2.3),
                    pt(bounds, 13.8, 4.3),
                );
                p.cubic_bezier_to(
                    pt(bounds, 8.0, 13.0),
                    pt(bounds, 13.8, 11.2),
                    pt(bounds, 11.4, 13.0),
                );
                p.line_to(pt(bounds, 5.2, 12.6));
                p.line_to(pt(bounds, 2.6, 13.6));
                p.line_to(pt(bounds, 3.4, 10.7));
                p.cubic_bezier_to(
                    pt(bounds, 2.2, 7.6),
                    pt(bounds, 2.3, 9.4),
                    pt(bounds, 2.2, 7.6),
                );
                p.cubic_bezier_to(
                    pt(bounds, 8.0, 2.3),
                    pt(bounds, 2.2, 4.3),
                    pt(bounds, 4.5, 2.3),
                );
                p.close();
                if let Ok(path) = p.build() {
                    window.paint_path(path, color);
                }
            }
            IconKind::Layers => {
                let mut p = PathBuilder::stroke(px(stroke_w));
                add_polyline(
                    &mut p,
                    bounds,
                    &[(8.0, 2.2), (13.6, 5.2), (8.0, 8.2), (2.4, 5.2)],
                    true,
                );
                add_polyline(
                    &mut p,
                    bounds,
                    &[(2.4, 8.1), (8.0, 11.1), (13.6, 8.1)],
                    false,
                );
                add_polyline(
                    &mut p,
                    bounds,
                    &[(2.4, 11.0), (8.0, 14.0), (13.6, 11.0)],
                    false,
                );
                if let Ok(path) = p.build() {
                    window.paint_path(path, color);
                }
            }
            IconKind::Gear => {
                let mut p = PathBuilder::stroke(px(stroke_w));
                add_circle(&mut p, bounds, 8.0, 8.0, 2.3);
                add_circle(&mut p, bounds, 8.0, 8.0, 5.0);
                for i in 0..8 {
                    let a = (i as f32) * std::f32::consts::FRAC_PI_4;
                    let x1 = 8.0 + 4.9 * a.cos();
                    let y1 = 8.0 + 4.9 * a.sin();
                    let x2 = 8.0 + 6.7 * a.cos();
                    let y2 = 8.0 + 6.7 * a.sin();
                    add_polyline(&mut p, bounds, &[(x1, y1), (x2, y2)], false);
                }
                if let Ok(path) = p.build() {
                    window.paint_path(path, color);
                }
            }
            IconKind::Puzzle => {
                let mut p = PathBuilder::stroke(px(stroke_w));
                p.move_to(pt(bounds, 3.2, 4.4));
                p.line_to(pt(bounds, 6.2, 4.4));
                p.cubic_bezier_to(
                    pt(bounds, 9.8, 4.4),
                    pt(bounds, 6.2, 2.1),
                    pt(bounds, 9.8, 2.1),
                );
                p.line_to(pt(bounds, 12.6, 4.4));
                p.line_to(pt(bounds, 12.6, 7.1));
                p.cubic_bezier_to(
                    pt(bounds, 12.6, 10.5),
                    pt(bounds, 14.8, 7.1),
                    pt(bounds, 14.8, 10.5),
                );
                p.line_to(pt(bounds, 12.6, 13.0));
                p.line_to(pt(bounds, 3.2, 13.0));
                p.line_to(pt(bounds, 3.2, 10.2));
                p.cubic_bezier_to(
                    pt(bounds, 3.2, 7.0),
                    pt(bounds, 5.1, 10.2),
                    pt(bounds, 5.1, 7.0),
                );
                p.line_to(pt(bounds, 3.2, 4.4));
                p.close();
                if let Ok(path) = p.build() {
                    window.paint_path(path, color);
                }
            }
            IconKind::Search => {
                let mut p = PathBuilder::stroke(px(stroke_w));
                add_circle(&mut p, bounds, 7.0, 7.0, 4.2);
                add_polyline(&mut p, bounds, &[(10.1, 10.1), (13.6, 13.6)], false);
                if let Ok(path) = p.build() {
                    window.paint_path(path, color);
                }
            }
            IconKind::Bolt => {
                let mut p = PathBuilder::stroke(px(stroke_w));
                add_polyline(
                    &mut p,
                    bounds,
                    &[
                        (9.4, 2.0),
                        (4.0, 8.8),
                        (8.0, 8.8),
                        (6.6, 14.2),
                        (12.2, 7.2),
                        (8.2, 7.2),
                    ],
                    true,
                );
                if let Ok(path) = p.build() {
                    window.paint_path(path, color);
                }
            }
            IconKind::Branch => {
                let mut p = PathBuilder::stroke(px(stroke_w));
                add_circle(&mut p, bounds, 4.6, 3.6, 1.5);
                add_circle(&mut p, bounds, 4.6, 12.4, 1.5);
                add_circle(&mut p, bounds, 11.6, 6.2, 1.5);
                add_polyline(&mut p, bounds, &[(4.6, 5.1), (4.6, 10.9)], false);
                p.move_to(pt(bounds, 4.6, 10.8));
                p.cubic_bezier_to(
                    pt(bounds, 11.6, 7.7),
                    pt(bounds, 4.6, 8.4),
                    pt(bounds, 11.6, 9.8),
                );
                if let Ok(path) = p.build() {
                    window.paint_path(path, color);
                }
            }
            IconKind::InfoHex => {
                let mut p = PathBuilder::stroke(px(stroke_w));
                add_polyline(
                    &mut p,
                    bounds,
                    &[
                        (8.0, 2.0),
                        (13.2, 5.0),
                        (13.2, 11.0),
                        (8.0, 14.0),
                        (2.8, 11.0),
                        (2.8, 5.0),
                    ],
                    true,
                );
                add_polyline(&mut p, bounds, &[(8.0, 5.4), (8.0, 5.9)], false);
                add_polyline(&mut p, bounds, &[(8.0, 7.4), (8.0, 11.1)], false);
                if let Ok(path) = p.build() {
                    window.paint_path(path, color);
                }
            }
            IconKind::Folder => {
                let mut p = PathBuilder::stroke(px(stroke_w));
                add_polyline(
                    &mut p,
                    bounds,
                    &[
                        (2.2, 4.0),
                        (2.2, 12.6),
                        (13.8, 12.6),
                        (13.8, 5.4),
                        (8.0, 5.4),
                        (6.5, 3.8),
                        (2.2, 3.8),
                    ],
                    true,
                );
                if let Ok(path) = p.build() {
                    window.paint_path(path, color);
                }
            }
            IconKind::Terminal => {
                let mut p = PathBuilder::stroke(px(stroke_w));
                add_polyline(
                    &mut p,
                    bounds,
                    &[(3.0, 4.4), (7.2, 8.0), (3.0, 11.6)],
                    false,
                );
                add_polyline(&mut p, bounds, &[(8.4, 11.6), (13.4, 11.6)], false);
                if let Ok(path) = p.build() {
                    window.paint_path(path, color);
                }
            }
            IconKind::Edit => {
                let mut p = PathBuilder::stroke(px(stroke_w));
                add_polyline(
                    &mut p,
                    bounds,
                    &[
                        (11.2, 2.8),
                        (13.4, 5.0),
                        (5.6, 12.8),
                        (2.8, 13.4),
                        (3.4, 10.6),
                    ],
                    true,
                );
                add_polyline(&mut p, bounds, &[(9.5, 4.5), (11.7, 6.7)], false);
                if let Ok(path) = p.build() {
                    window.paint_path(path, color);
                }
            }
            IconKind::Target => {
                let mut p = PathBuilder::stroke(px(stroke_w));
                add_circle(&mut p, bounds, 8.0, 8.0, 5.6);
                add_circle(&mut p, bounds, 8.0, 8.0, 3.1);
                add_circle(&mut p, bounds, 8.0, 8.0, 0.9);
                if let Ok(path) = p.build() {
                    window.paint_path(path, color);
                }
            }
            IconKind::Send => {
                let mut p = PathBuilder::fill();
                add_polyline(
                    &mut p,
                    bounds,
                    &[
                        (2.4, 2.8),
                        (14.0, 8.0),
                        (2.4, 13.2),
                        (4.8, 9.0),
                        (9.6, 8.0),
                        (4.8, 7.0),
                    ],
                    true,
                );
                if let Ok(path) = p.build() {
                    window.paint_path(path, color);
                }
            }
            IconKind::Stop => {
                let mut p = PathBuilder::fill();
                add_polyline(
                    &mut p,
                    bounds,
                    &[(4.0, 4.0), (12.0, 4.0), (12.0, 12.0), (4.0, 12.0)],
                    true,
                );
                if let Ok(path) = p.build() {
                    window.paint_path(path, color);
                }
            }
            IconKind::ChevronDown => {
                let mut p = PathBuilder::stroke(px(stroke_w));
                add_polyline(
                    &mut p,
                    bounds,
                    &[(4.2, 6.0), (8.0, 10.0), (11.8, 6.0)],
                    false,
                );
                if let Ok(path) = p.build() {
                    window.paint_path(path, color);
                }
            }
            IconKind::ChevronRight => {
                let mut p = PathBuilder::stroke(px(stroke_w));
                add_polyline(
                    &mut p,
                    bounds,
                    &[(6.0, 4.2), (10.0, 8.0), (6.0, 11.8)],
                    false,
                );
                if let Ok(path) = p.build() {
                    window.paint_path(path, color);
                }
            }
            IconKind::SidebarToggle => {
                let mut p = PathBuilder::stroke(px(stroke_w));
                add_polyline(
                    &mut p,
                    bounds,
                    &[(2.4, 3.0), (13.6, 3.0), (13.6, 13.0), (2.4, 13.0)],
                    true,
                );
                add_polyline(&mut p, bounds, &[(6.2, 3.0), (6.2, 13.0)], false);
                if let Ok(path) = p.build() {
                    window.paint_path(path, color);
                }
            }
            IconKind::ArrowDown => {
                let mut p = PathBuilder::stroke(px(stroke_w));
                add_polyline(&mut p, bounds, &[(8.0, 3.0), (8.0, 12.6)], false);
                add_polyline(
                    &mut p,
                    bounds,
                    &[(4.4, 9.2), (8.0, 12.8), (11.6, 9.2)],
                    false,
                );
                if let Ok(path) = p.build() {
                    window.paint_path(path, color);
                }
            }
            IconKind::Close => {
                let mut p = PathBuilder::stroke(px(stroke_w));
                add_polyline(&mut p, bounds, &[(4.0, 4.0), (12.0, 12.0)], false);
                add_polyline(&mut p, bounds, &[(12.0, 4.0), (4.0, 12.0)], false);
                if let Ok(path) = p.build() {
                    window.paint_path(path, color);
                }
            }
            IconKind::Ellipsis => {
                let mut p = PathBuilder::fill();
                for x in [4.0, 8.0, 12.0] {
                    add_circle(&mut p, bounds, x, 8.0, 1.15);
                }
                if let Ok(path) = p.build() {
                    window.paint_path(path, color);
                }
            }
            IconKind::Pin => {
                let mut p = PathBuilder::stroke(px(stroke_w));
                // Cabeça do alfinete.
                add_polyline(
                    &mut p,
                    bounds,
                    &[(5.4, 2.8), (10.6, 2.8), (10.0, 6.4), (8.0, 8.0), (6.0, 6.4)],
                    true,
                );
                // Haste.
                add_polyline(&mut p, bounds, &[(8.0, 8.0), (8.0, 13.4)], false);
                if let Ok(path) = p.build() {
                    window.paint_path(path, color);
                }
            }
            IconKind::Archive => {
                let mut p = PathBuilder::stroke(px(stroke_w));
                // Tampa.
                add_polyline(
                    &mut p,
                    bounds,
                    &[(2.8, 3.4), (13.2, 3.4), (13.2, 6.2), (2.8, 6.2)],
                    true,
                );
                // Corpo.
                add_polyline(
                    &mut p,
                    bounds,
                    &[(4.0, 6.2), (4.0, 12.8), (12.0, 12.8), (12.0, 6.2)],
                    false,
                );
                // Fenda.
                add_polyline(&mut p, bounds, &[(6.4, 8.6), (9.6, 8.6)], false);
                if let Ok(path) = p.build() {
                    window.paint_path(path, color);
                }
            }
            IconKind::Trash => {
                let mut p = PathBuilder::stroke(px(stroke_w));
                // Tampa.
                add_polyline(&mut p, bounds, &[(3.4, 4.4), (12.6, 4.4)], false);
                // Alça.
                add_polyline(&mut p, bounds, &[(6.2, 4.4), (6.2, 2.8), (9.8, 2.8), (9.8, 4.4)], false);
                // Corpo.
                add_polyline(
                    &mut p,
                    bounds,
                    &[(4.6, 4.4), (5.2, 13.2), (10.8, 13.2), (11.4, 4.4)],
                    false,
                );
                if let Ok(path) = p.build() {
                    window.paint_path(path, color);
                }
            }
        },
    )
    .size(px(size))
    .flex_none()
}

/// Equalizador vertical de 5 barras usado no chip do header e no compositor.
pub fn equalizer_bars(
    id_prefix: impl Into<String>,
    color: Rgba,
    animated: bool,
    height: f32,
) -> Div {
    let prefix = id_prefix.into();
    let min_h = (height * 0.24).max(3.0);

    div()
        .flex()
        .items_center()
        .gap(px(2.))
        .h(px(height))
        .flex_none()
        .children(
            EQUALIZER_BASE_RATIOS
                .into_iter()
                .enumerate()
                .map(|(idx, ratio)| {
                    let static_h = (height * ratio).max(min_h);
                    let bar = div().w(px(2.)).h(px(static_h)).rounded_full().bg(color);
                    if animated {
                        let phase = idx as f32 * 0.9;
                        bar.with_animation(
                            SharedString::from(format!("{}-bar-{}", prefix, idx)),
                            Animation::new(DURATION_WAVE).repeat(),
                            move |element, delta| {
                                let wave =
                                    (delta * std::f32::consts::TAU - phase).sin() * 0.5 + 0.5;
                                let dyn_h = min_h
                                    + (height - min_h) * (0.25 + 0.75 * wave * ratio.max(0.55));
                                element.h(px(dyn_h)).opacity(0.45 + 0.55 * wave)
                            },
                        )
                        .into_any_element()
                    } else {
                        bar.opacity(0.85).into_any_element()
                    }
                }),
        )
}

/// Spinner radial de 8 pontos para o estado de execução ao vivo.
pub fn radial_dot_spinner(id_prefix: impl Into<String>, color: Rgba) -> Div {
    let prefix = id_prefix.into();
    let dot_count = 8usize;
    let dot_size = 2.6_f32;
    let radius = 5.4_f32;
    let center = 8.0_f32;

    div()
        .relative()
        .size(px(16.))
        .flex_none()
        .children((0..dot_count).map(|idx| {
            let (cx, cy) = radial_dot_position(idx, dot_count, radius, center);
            let phase = (idx as f32 / dot_count as f32) * std::f32::consts::TAU;
            div()
                .absolute()
                .left(px(cx - dot_size * 0.5))
                .top(px(cy - dot_size * 0.5))
                .size(px(dot_size))
                .rounded_full()
                .bg(color)
                .with_animation(
                    SharedString::from(format!("{}-dot-{}", prefix, idx)),
                    Animation::new(DURATION_WAVE).repeat(),
                    move |element, delta| {
                        let wave = (delta * std::f32::consts::TAU - phase).sin() * 0.5 + 0.5;
                        element.opacity(0.18 + 0.82 * wave * wave)
                    },
                )
        }))
}

/// Desenha um paralelogramo inclinado para a direita ocupando os limites do `canvas`.
fn paint_parallelogram(
    bounds: Bounds<Pixels>,
    fill: bool,
    stroke_w: f32,
    color: Rgba,
    window: &mut gpui::Window,
) {
    let skew = bounds.size.height * 0.42;
    let w = bounds.size.width - skew;
    let h = bounds.size.height;
    let p0 = point(bounds.origin.x + skew, bounds.origin.y + px(0.5));
    let p1 = point(
        bounds.origin.x + skew + w - px(0.5),
        bounds.origin.y + px(0.5),
    );
    let p2 = point(bounds.origin.x + w - px(0.5), bounds.origin.y + h - px(0.5));
    let p3 = point(bounds.origin.x + px(0.5), bounds.origin.y + h - px(0.5));

    let mut builder = if fill {
        PathBuilder::fill()
    } else {
        PathBuilder::stroke(px(stroke_w))
    };
    builder.move_to(p0);
    builder.line_to(p1);
    builder.line_to(p2);
    builder.line_to(p3);
    builder.close();
    if let Ok(path) = builder.build() {
        window.paint_path(path, color);
    }
}

/// Intensidade de preenchimento do segmento `idx` num instante `delta` (`0..1`) para a onda inclinada.
pub fn slanted_segment_opacity(idx: usize, segments: usize, delta: f32) -> f32 {
    if segments == 0 {
        return 0.0;
    }
    let head = delta * segments as f32;
    let dist = (head - idx as f32).rem_euclid(segments as f32);
    let band = (segments as f32 * 0.58).max(3.0);
    if dist < band {
        let edge = (band - dist).clamp(0.0, 1.0);
        (0.35 + 0.65 * edge).clamp(0.0, 1.0)
    } else {
        0.0
    }
}

/// Barra de progresso em paralelogramos inclinados (12 segmentos no padrão do mockup).
pub fn slanted_progress_bar(
    id_prefix: impl Into<String>,
    fill_color: Rgba,
    border_color: Rgba,
    segments: usize,
) -> Div {
    let prefix = id_prefix.into();
    let count = segments.max(4);
    div()
        .flex()
        .items_center()
        .gap(px(3.))
        .flex_none()
        .children((0..count).map(|idx| {
            let outline = canvas(
                |_bounds, _window, _cx| (),
                move |bounds, _, window, _cx| {
                    paint_parallelogram(bounds, false, 1.0, border_color, window);
                },
            )
            .size_full();

            let filled = canvas(
                |_bounds, _window, _cx| (),
                move |bounds, _, window, _cx| {
                    paint_parallelogram(bounds, true, 1.0, fill_color, window);
                },
            )
            .size_full()
            .with_animation(
                SharedString::from(format!("{}-seg-{}", prefix, idx)),
                Animation::new(Duration::from_millis(1800)).repeat(),
                move |element, delta| element.opacity(slanted_segment_opacity(idx, count, delta)),
            );

            div()
                .relative()
                .w(px(11.))
                .h(px(10.))
                .flex_none()
                .child(outline)
                .child(div().absolute().inset_0().child(filled))
        }))
}

/// Três quadrados pulsantes em sequência exibidos durante streaming de tokens.
pub fn pulsing_squares(id_prefix: impl Into<String>, color: Rgba) -> Div {
    let prefix = id_prefix.into();
    let phases = [0.0_f32, 0.9, 1.8];
    div()
        .flex()
        .items_center()
        .gap(px(6.))
        .h(px(10.))
        .children(phases.into_iter().enumerate().map(|(idx, phase)| {
            div()
                .size(px(4.5))
                .rounded(px(1.))
                .bg(color)
                .with_animation(
                    SharedString::from(format!("{}-sq-{}", prefix, idx)),
                    Animation::new(DURATION_WAVE).repeat(),
                    move |element, delta| {
                        let wave = (delta * std::f32::consts::TAU - phase).sin() * 0.5 + 0.5;
                        element.opacity(0.28 + 0.72 * wave)
                    },
                )
        }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn equalizer_ratios_have_five_centered_bars() {
        assert_eq!(EQUALIZER_BASE_RATIOS.len(), 5);
        assert_eq!(EQUALIZER_BASE_RATIOS[2], 1.0);
        assert!(EQUALIZER_BASE_RATIOS.iter().all(|r| *r > 0.0 && *r <= 1.0));
    }

    #[test]
    fn radial_dot_spinner_positions_points_on_circle() {
        let radius = 5.4;
        let center = 8.0;
        for i in 0..8 {
            let (x, y) = radial_dot_position(i, 8, radius, center);
            let dist = ((x - center).powi(2) + (y - center).powi(2)).sqrt();
            assert!((dist - radius).abs() < 1e-4);
        }
    }

    #[test]
    fn slanted_segments_remain_bounded_and_animate() {
        let mut active_at_start = 0;
        for i in 0..12 {
            let op = slanted_segment_opacity(i, 12, 0.5);
            assert!((0.0..=1.0).contains(&op));
            if op > 0.0 {
                active_at_start += 1;
            }
        }
        assert!((5..=9).contains(&active_at_start));
    }
}
