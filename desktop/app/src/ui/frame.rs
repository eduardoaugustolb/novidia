/// Geometria das três colunas do frame, espelhando o shell do harness original.
///
/// A coluna central encolhe primeiro; a coluna direita perde a faixa antes do
/// centro cair abaixo do mínimo. A barra lateral nunca cede espaço aqui.
use gpui::px;

/// Largura mínima da coluna central enquanto a coluna direita está aberta.
pub const CENTER_MIN: f32 = 400.0;
/// Menor largura aceita para a barra lateral arrastada.
pub const SIDEBAR_MIN: f32 = 220.0;
/// Maior largura aceita para a barra lateral arrastada.
pub const SIDEBAR_MAX: f32 = 420.0;
/// Largura da barra lateral antes de qualquer arrasto do usuário.
pub const SIDEBAR_DEFAULT: f32 = 248.0;
/// Trilho de ícones da barra lateral recolhida, entre 16px de padding.
pub const SIDEBAR_COLLAPSED: f32 = 56.0;
/// Abaixo dessa largura a barra lateral sobrepõe o conteúdo principal.
pub const SIDEBAR_DRAWER_BREAKPOINT: f32 = 768.0;
/// Abaixo dessa largura a barra lateral recolhe sozinha para o trilho.
pub const SIDEBAR_AUTO_COLLAPSE: f32 = 1024.0;
/// Menor largura aceita para o painel direito.
pub const RIGHTBAR_MIN: f32 = 300.0;
/// Maior fração da janela ocupada pelo painel direito.
pub const RIGHTBAR_MAX_RATIO: f32 = 0.7;
/// Fração da janela ocupada pelo painel direito na primeira abertura.
pub const RIGHTBAR_DEFAULT_RATIO: f32 = 0.45;

/// Larguras resolvidas para um frame.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Columns {
    /// Largura da barra lateral.
    pub sidebar: f32,
    /// Largura da coluna central.
    pub center: f32,
    /// Largura da faixa do painel direito.
    pub rightbar: f32,
}

/// Limita uma largura de painel ao intervalo contratado.
pub fn clamp_width(value: f32, min: f32, max: f32) -> f32 {
    value.min(max).max(min).round()
}

/// Resolve as três larguras de coluna para uma janela.
pub fn compute_columns(
    viewport: f32,
    sidebar: f32,
    rightbar: f32,
    collapsed_width: f32,
    centered_sidebar: bool,
) -> Columns {
    let sidebar = if sidebar == 0.0 {
        collapsed_width
    } else if centered_sidebar {
        viewport / 2.0
    } else {
        clamp_width(sidebar, SIDEBAR_MIN, SIDEBAR_MAX)
    };
    let available = viewport - sidebar - CENTER_MIN;
    let rightbar = if rightbar == 0.0 || available < RIGHTBAR_MIN {
        0.0
    } else {
        available.min(clamp_width(
            rightbar,
            RIGHTBAR_MIN,
            viewport * RIGHTBAR_MAX_RATIO,
        ))
    };
    Columns {
        sidebar,
        center: (viewport - sidebar - rightbar).max(0.0),
        rightbar,
    }
}

/// Largura da faixa direita na primeira abertura, como fração da janela.
pub fn rightbar_default_width(viewport: f32) -> f32 {
    (viewport * RIGHTBAR_DEFAULT_RATIO).round()
}

/// Converte uma largura em pixels do gpUI.
pub fn to_px(value: f32) -> gpui::AbsoluteLength {
    gpui::AbsoluteLength::Pixels(px(value))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clamp_respects_the_contract() {
        assert_eq!(clamp_width(10.0, 100.0, 200.0), 100.0);
        assert_eq!(clamp_width(500.0, 100.0, 200.0), 200.0);
        assert_eq!(clamp_width(150.4, 100.0, 200.0), 150.0);
    }

    #[test]
    fn three_columns_fit_a_wide_window() {
        let columns = compute_columns(1600.0, SIDEBAR_DEFAULT, 400.0, SIDEBAR_COLLAPSED, false);
        assert_eq!(columns.sidebar, 248.0);
        assert_eq!(columns.rightbar, 400.0);
        assert_eq!(columns.center, 952.0);
    }

    #[test]
    fn rightbar_loses_its_track_before_the_center_shrinks() {
        let columns = compute_columns(800.0, SIDEBAR_DEFAULT, 400.0, SIDEBAR_COLLAPSED, false);
        assert_eq!(columns.rightbar, 0.0);
        assert_eq!(columns.center, 552.0);
    }

    #[test]
    fn collapsed_sidebar_keeps_the_icon_rail() {
        let columns = compute_columns(1400.0, 0.0, 0.0, SIDEBAR_COLLAPSED, false);
        assert_eq!(columns.sidebar, 56.0);
        assert_eq!(columns.center, 1344.0);
    }

    #[test]
    fn sidebar_is_clamped_to_its_range() {
        let wide = compute_columns(2000.0, 900.0, 0.0, SIDEBAR_COLLAPSED, false);
        assert_eq!(wide.sidebar, SIDEBAR_MAX);
        let narrow = compute_columns(2000.0, 100.0, 0.0, SIDEBAR_COLLAPSED, false);
        assert_eq!(narrow.sidebar, SIDEBAR_MIN);
    }

    #[test]
    fn centered_sidebar_takes_half_of_the_window() {
        let columns = compute_columns(1200.0, SIDEBAR_DEFAULT, 0.0, SIDEBAR_COLLAPSED, true);
        assert_eq!(columns.sidebar, 600.0);
    }

    #[test]
    fn rightbar_default_follows_the_window_ratio() {
        assert_eq!(rightbar_default_width(1200.0), 540.0);
    }
}
