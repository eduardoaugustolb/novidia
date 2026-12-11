//! Tokens de movimento, curvas de Emil Kowalski (`emil-design-eng`) e sombras
//! de elevação.
//!
//! O gpUI 0.2.2 valida via `debug_assert!((0.0..=1.0).contains(&delta))` que
//! toda função de easing permanece estritamente no intervalo `[0.0, 1.0]`.
//! Todas as curvas abaixo usam Bézier cúbica avaliada com método de Newton
//! e clamp estrito em `[0.0, 1.0]`.

use std::time::Duration;

use gpui::{BoxShadow, hsla, point, px};

use crate::theme::{ThemeMode, mode};

/// Feedback imediato de pressão/micro-interação (140ms).
pub const DURATION_PRESS: Duration = Duration::from_millis(140);
/// Saída suave de popovers, modais e notificações (160ms).
pub const DURATION_EXIT: Duration = Duration::from_millis(240);
/// Popovers acionados por clique a partir do gatilho (190ms).
pub const DURATION_POPOVER: Duration = Duration::from_millis(260);
/// Micro-interações e revelações rápidas (190ms).
pub const DURATION_FAST: Duration = Duration::from_millis(190);
/// Entrada de mensagens, troca de abas e disclosure (230ms).
pub const DURATION_NORMAL: Duration = Duration::from_millis(230);
/// Notificações flutuantes (250ms).
pub const DURATION_TOAST: Duration = Duration::from_millis(300);
/// Drawers laterais, painéis deslizantes e modais (280ms).
pub const DURATION_SHEET: Duration = Duration::from_millis(280);
/// Onda de pontos de pensamento/streaming (1.2s — pulso ágil aumenta percepção de velocidade).
pub const DURATION_WAVE: Duration = Duration::from_millis(1200);
/// Respiração contínua de status em andamento (1.4s).
pub const DURATION_BREATHE: Duration = Duration::from_millis(1400);
/// Respiração suave do cursor de texto (950ms).
pub const DURATION_CURSOR: Duration = Duration::from_millis(950);

/// Avalia uma curva `cubic-bezier(x1, y1, x2, y2)` em `t` usando 6 iterações de Newton.
pub fn cubic_bezier(x1: f32, y1: f32, x2: f32, y2: f32, t: f32) -> f32 {
    let target = t.clamp(0.0, 1.0);
    if target <= 0.0 {
        return 0.0;
    }
    if target >= 1.0 {
        return 1.0;
    }

    let sample_x = |u: f32| -> f32 {
        let inv = 1.0 - u;
        3.0 * inv * inv * u * x1 + 3.0 * inv * u * u * x2 + u * u * u
    };
    let sample_dx = |u: f32| -> f32 {
        let inv = 1.0 - u;
        3.0 * inv * inv * x1 + 6.0 * inv * u * (x2 - x1) + 3.0 * u * u * (1.0 - x2)
    };
    let sample_y = |u: f32| -> f32 {
        let inv = 1.0 - u;
        3.0 * inv * inv * u * y1 + 3.0 * inv * u * u * y2 + u * u * u
    };

    let mut u = target;
    for _ in 0..6 {
        let err = sample_x(u) - target;
        if err.abs() < 1e-5 {
            break;
        }
        let dx = sample_dx(u);
        if dx.abs() < 1e-5 {
            break;
        }
        u = (u - err / dx).clamp(0.0, 1.0);
    }

    sample_y(u).clamp(0.0, 1.0)
}

/// Curva strong ease-out de Emil Kowalski: `cubic-bezier(0.23, 1, 0.32, 1)`.
///
/// Começa rápida e assenta com suavidade — ideal para entradas e popovers.
pub fn ease_out_emil(delta: f32) -> f32 {
    cubic_bezier(0.23, 1.0, 0.32, 1.0, delta)
}

/// Curva iOS/Vaul para drawers e sheets: `cubic-bezier(0.32, 0.72, 0, 1)`.
pub fn ease_drawer(delta: f32) -> f32 {
    cubic_bezier(0.32, 0.72, 0.0, 1.0, delta)
}

/// Curva simétrica para movimentos contínuos na tela: `cubic-bezier(0.77, 0, 0.175, 1)`.
pub fn ease_in_out_emil(delta: f32) -> f32 {
    cubic_bezier(0.77, 0.0, 0.175, 1.0, delta)
}

/// Alias legado apontando para [`ease_out_emil`].
pub fn ease_out_apple(delta: f32) -> f32 {
    ease_out_emil(delta)
}

/// Progresso normalizado para itens com atraso escalonado (stagger não-uniforme).
pub fn stagger_progress(delta: f32, delay_fraction: f32) -> f32 {
    let delay = delay_fraction.clamp(0.0, 0.9);
    let local = ((delta.clamp(0.0, 1.0) - delay) / (1.0 - delay)).clamp(0.0, 1.0);
    ease_out_emil(local)
}

/// Sombra suave do card do compositor ancorado na conversa.
pub fn shadow_composer() -> Vec<BoxShadow> {
    let alpha = match mode() {
        ThemeMode::Dark => 0.28,
        ThemeMode::Light => 0.08,
    };
    vec![BoxShadow {
        color: hsla(0.0, 0.0, 0.0, alpha),
        offset: point(px(0.), px(6.)),
        blur_radius: px(20.),
        spread_radius: px(-2.),
    }]
}

/// Sombra de popovers flutuantes (seletor de modelo, contexto, menus).
pub fn shadow_popover() -> Vec<BoxShadow> {
    let (primary, ambient) = match mode() {
        ThemeMode::Dark => (0.45, 0.20),
        ThemeMode::Light => (0.14, 0.06),
    };
    vec![
        BoxShadow {
            color: hsla(0.0, 0.0, 0.0, primary),
            offset: point(px(0.), px(10.)),
            blur_radius: px(28.),
            spread_radius: px(-4.),
        },
        BoxShadow {
            color: hsla(0.0, 0.0, 0.0, ambient),
            offset: point(px(0.), px(2.)),
            blur_radius: px(8.),
            spread_radius: px(0.),
        },
    ]
}

/// Sombra de drawers e sheets sobrepostos ao conteúdo.
pub fn shadow_sheet() -> Vec<BoxShadow> {
    let alpha = match mode() {
        ThemeMode::Dark => 0.52,
        ThemeMode::Light => 0.18,
    };
    vec![BoxShadow {
        color: hsla(0.0, 0.0, 0.0, alpha),
        offset: point(px(0.), px(12.)),
        blur_radius: px(36.),
        spread_radius: px(0.),
    }]
}

/// Sombra de pílulas de notificação (toasts) no topo da tela.
pub fn shadow_toast() -> Vec<BoxShadow> {
    let alpha = match mode() {
        ThemeMode::Dark => 0.40,
        ThemeMode::Light => 0.14,
    };
    vec![BoxShadow {
        color: hsla(0.0, 0.0, 0.0, alpha),
        offset: point(px(0.), px(8.)),
        blur_radius: px(24.),
        spread_radius: px(-2.),
    }]
}

/// Brilho neutro para ações de destaque (+ Nova sessão, aba ativa e Painel).
pub fn shadow_accent_glow() -> Vec<BoxShadow> {
    match mode() {
        ThemeMode::Dark => vec![
            BoxShadow {
                color: crate::theme::alpha_of(crate::theme::palette().brand_primary, 0.18).into(),
                offset: point(px(0.), px(0.)),
                blur_radius: px(16.),
                spread_radius: px(0.),
            },
            BoxShadow {
                color: crate::theme::alpha_of(crate::theme::palette().brand_primary, 0.10).into(),
                offset: point(px(0.), px(2.)),
                blur_radius: px(6.),
                spread_radius: px(0.),
            },
        ],
        ThemeMode::Light => vec![BoxShadow {
            color: hsla(0., 0., 0., 0.12),
            offset: point(px(0.), px(2.)),
            blur_radius: px(10.),
            spread_radius: px(0.),
        }],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn assert_curve_bounded_and_monotonic(curve: fn(f32) -> f32) {
        assert_eq!(curve(-0.5), 0.0);
        assert_eq!(curve(0.0), 0.0);
        assert_eq!(curve(1.0), 1.0);
        assert_eq!(curve(1.5), 1.0);

        let mut previous = 0.0;
        for step in 0..=100 {
            let t = step as f32 / 100.0;
            let value = curve(t);
            assert!((0.0..=1.0).contains(&value));
            assert!(value + 1e-5 >= previous);
            previous = value;
        }
    }

    #[test]
    fn all_emil_curves_are_bounded_and_monotonic() {
        assert_curve_bounded_and_monotonic(ease_out_emil);
        assert_curve_bounded_and_monotonic(ease_drawer);
        assert_curve_bounded_and_monotonic(ease_in_out_emil);
        assert_curve_bounded_and_monotonic(ease_out_apple);
    }

    #[test]
    fn stagger_progress_delays_item_entrance_cleanly() {
        assert_eq!(stagger_progress(0.0, 0.2), 0.0);
        assert_eq!(stagger_progress(0.2, 0.2), 0.0);
        assert!(stagger_progress(0.6, 0.2) > 0.5);
        assert_eq!(stagger_progress(1.0, 0.2), 1.0);
    }

    #[test]
    fn shadows_are_non_empty() {
        assert!(!shadow_composer().is_empty());
        assert!(!shadow_popover().is_empty());
        assert!(!shadow_sheet().is_empty());
        assert!(!shadow_toast().is_empty());
        assert!(!shadow_accent_glow().is_empty());
    }
}
