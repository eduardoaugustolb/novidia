/// Estado de layout do frame: preferências de coluna e painel direito.
///
/// Espelha a store de layout do harness original: a largura da barra lateral
/// **é** sua preferência, a largura do painel direito persiste entre resizes e
/// fechamentos, e as concessões responsivas nunca reescrevem as preferências.
use crate::ui::frame::{
    CENTER_MIN, RIGHTBAR_DEFAULT_RATIO, RIGHTBAR_MAX_RATIO, RIGHTBAR_MIN, SIDEBAR_AUTO_COLLAPSE,
    SIDEBAR_COLLAPSED, SIDEBAR_DEFAULT, SIDEBAR_DRAWER_BREAKPOINT, SIDEBAR_MAX, SIDEBAR_MIN,
    clamp_width,
};

/// Preferências e medições do frame.
#[derive(Clone, Debug, PartialEq)]
pub struct LayoutState {
    /// Largura preferida da barra lateral em pixels; zero significa recolhida.
    pub sidebar: f32,
    /// Última medição da janela.
    pub viewport_width: f32,
    /// Expansão manual sobre o trilho em janelas estreitas.
    pub narrow_expanded: bool,
    /// Largura preferida do painel direito; `None` antes da primeira abertura.
    pub rightbar: Option<f32>,
    /// Se o painel direito é desenhado.
    pub rightbar_shown: bool,
    /// Se a largura normal do painel direito reserva faixa na grade.
    pub rightbar_track: bool,
    /// Apresentação em tela cheia do painel direito.
    pub rightbar_fullscreen: bool,
    /// Suprime transições até a próxima ação de geometria.
    pub rightbar_instant: bool,
}

impl Default for LayoutState {
    fn default() -> Self {
        Self {
            sidebar: SIDEBAR_DEFAULT,
            viewport_width: 1280.0,
            narrow_expanded: false,
            rightbar: None,
            rightbar_shown: false,
            rightbar_track: false,
            rightbar_fullscreen: false,
            rightbar_instant: false,
        }
    }
}

/// Modos de apresentação do painel direito.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RightbarMode {
    /// Painel ancorado à direita, sobrepondo o centro quando necessário.
    Normal,
    /// Painel em tela cheia, escondendo o handle de resize.
    Fullscreen,
}

impl LayoutState {
    /// Cria o estado com a janela medida.
    pub fn with_viewport(viewport_width: f32) -> Self {
        Self {
            viewport_width,
            ..Self::default()
        }
    }

    /// Verdadeiro quando a janela é estreita e a sidebar recolhe sozinha.
    pub fn is_narrow(&self) -> bool {
        self.viewport_width < SIDEBAR_AUTO_COLLAPSE
    }

    /// Verdadeiro quando a sidebar vira drawer sobreposto ao conteúdo.
    pub fn is_drawer(&self) -> bool {
        self.viewport_width < SIDEBAR_DRAWER_BREAKPOINT
    }

    /// Verdadeiro quando a sidebar está no trilho de ícones.
    pub fn is_collapsed(&self) -> bool {
        if self.is_narrow() {
            !self.narrow_expanded
        } else {
            self.sidebar == 0.0
        }
    }

    /// Largura preferida da sidebar para o frame atual.
    pub fn sidebar_preference(&self) -> f32 {
        if self.is_collapsed() {
            0.0
        } else if self.sidebar == 0.0 {
            SIDEBAR_DEFAULT
        } else {
            self.sidebar
        }
    }

    /// Largura da faixa do painel direito quando ele reserva espaço.
    pub fn rightbar_track_width(&self) -> f32 {
        if !self.rightbar_shown {
            return 0.0;
        }
        if !self.rightbar_track {
            return 0.0;
        }
        self.rightbar_width()
    }

    /// Largura preferida do painel direito, já limitada ao intervalo atual.
    pub fn rightbar_width(&self) -> f32 {
        let preference = self
            .rightbar
            .unwrap_or_else(|| (self.viewport_width * RIGHTBAR_DEFAULT_RATIO).round());
        clamp_width(
            preference,
            RIGHTBAR_MIN,
            (self.viewport_width * RIGHTBAR_MAX_RATIO).max(RIGHTBAR_MIN),
        )
    }

    /// Aplica uma nova medição da janela.
    pub fn set_viewport_width(&mut self, width: f32) {
        if self.viewport_width == width {
            return;
        }
        self.rightbar_instant = false;
        let crossed_auto =
            (self.viewport_width < SIDEBAR_AUTO_COLLAPSE) != (width < SIDEBAR_AUTO_COLLAPSE);
        let crossed_drawer = (self.viewport_width < SIDEBAR_DRAWER_BREAKPOINT)
            != (width < SIDEBAR_DRAWER_BREAKPOINT);
        if crossed_auto || crossed_drawer {
            self.narrow_expanded = false;
        }
        self.viewport_width = width;
    }

    /// Define a largura preferida da barra lateral.
    pub fn set_sidebar(&mut self, width: f32) {
        self.rightbar_instant = false;
        self.sidebar = clamp_width(width, SIDEBAR_MIN, SIDEBAR_MAX);
    }

    /// Recolhe ou expande a barra lateral.
    pub fn toggle_sidebar(&mut self) {
        self.rightbar_instant = false;
        if self.is_narrow() {
            self.narrow_expanded = !self.narrow_expanded;
        } else {
            self.sidebar = if self.sidebar == 0.0 {
                SIDEBAR_DEFAULT
            } else {
                0.0
            };
        }
    }

    /// Define a largura preferida do painel direito.
    pub fn set_rightbar(&mut self, width: f32) {
        self.rightbar_instant = false;
        let max = (self.viewport_width * RIGHTBAR_MAX_RATIO).max(RIGHTBAR_MIN);
        self.rightbar = Some(clamp_width(width, RIGHTBAR_MIN, max));
    }

    /// Abre o painel direito no modo pedido.
    pub fn open_rightbar(&mut self, mode: RightbarMode) {
        let (track, fullscreen) = match mode {
            RightbarMode::Normal => (true, false),
            RightbarMode::Fullscreen => (true, true),
        };
        if !self.rightbar_shown
            || self.rightbar_track != track
            || self.rightbar_fullscreen != fullscreen
        {
            self.rightbar_instant = self.rightbar_fullscreen && !fullscreen;
        }
        if !self.rightbar_shown && self.viewport_width < SIDEBAR_AUTO_COLLAPSE {
            self.narrow_expanded = false;
        }
        if self.rightbar.is_none() {
            self.rightbar = Some(
                (self.viewport_width * RIGHTBAR_DEFAULT_RATIO)
                    .round()
                    .max(RIGHTBAR_MIN),
            );
        }
        self.rightbar_shown = true;
        self.rightbar_track = track;
        self.rightbar_fullscreen = fullscreen;
    }

    /// Fecha o painel direito.
    pub fn close_rightbar(&mut self) {
        if self.rightbar_shown {
            self.rightbar_instant = self.rightbar_fullscreen;
        }
        self.rightbar_shown = false;
        self.rightbar_track = false;
        self.rightbar_fullscreen = false;
    }

    /// Largura do trilho quando a sidebar está recolhida.
    pub fn collapsed_width(&self) -> f32 {
        if self.is_drawer() {
            0.0
        } else {
            SIDEBAR_COLLAPSED
        }
    }

    /// Largura mínima do centro enquanto o painel direito reserva faixa.
    pub fn center_min(&self) -> f32 {
        if self.rightbar_track_width() > 0.0 {
            CENTER_MIN
        } else {
            0.0
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sidebar_toggle_uses_the_default_width() {
        let mut layout = LayoutState::default();
        layout.toggle_sidebar();
        assert_eq!(layout.sidebar, 0.0);
        layout.toggle_sidebar();
        assert_eq!(layout.sidebar, SIDEBAR_DEFAULT);
    }

    #[test]
    fn narrow_toggle_only_flips_the_override() {
        let mut layout = LayoutState::with_viewport(900.0);
        layout.set_sidebar(320.0);
        layout.toggle_sidebar();
        assert!(layout.narrow_expanded);
        assert_eq!(layout.sidebar, 320.0);
    }

    #[test]
    fn crossing_the_breakpoint_drops_the_override() {
        let mut layout = LayoutState::with_viewport(900.0);
        layout.narrow_expanded = true;
        layout.set_viewport_width(1400.0);
        assert!(!layout.narrow_expanded);
    }

    #[test]
    fn sidebar_width_is_clamped() {
        let mut layout = LayoutState::default();
        layout.set_sidebar(1000.0);
        assert_eq!(layout.sidebar, SIDEBAR_MAX);
        layout.set_sidebar(10.0);
        assert_eq!(layout.sidebar, SIDEBAR_MIN);
    }

    #[test]
    fn rightbar_opens_at_forty_five_percent() {
        let mut layout = LayoutState::with_viewport(1400.0);
        layout.open_rightbar(RightbarMode::Normal);
        assert!(layout.rightbar_shown);
        assert_eq!(layout.rightbar, Some(630.0));
        assert_eq!(layout.rightbar_track_width(), 630.0);
    }

    #[test]
    fn rightbar_keeps_its_width_after_closing() {
        let mut layout = LayoutState::with_viewport(1400.0);
        layout.open_rightbar(RightbarMode::Normal);
        layout.set_rightbar(500.0);
        layout.close_rightbar();
        assert_eq!(layout.rightbar, Some(500.0));
        assert!(!layout.rightbar_shown);
        assert_eq!(layout.rightbar_track_width(), 0.0);
    }

    #[test]
    fn fullscreen_mode_hides_the_outer_handle() {
        let mut layout = LayoutState::with_viewport(1400.0);
        layout.open_rightbar(RightbarMode::Fullscreen);
        assert!(layout.rightbar_fullscreen);
        assert!(layout.rightbar_track);
        layout.close_rightbar();
        assert!(layout.rightbar_instant);
    }

    #[test]
    fn collapsed_sidebar_keeps_the_rail_width() {
        let layout = LayoutState::with_viewport(1400.0);
        assert_eq!(layout.collapsed_width(), SIDEBAR_COLLAPSED);
        let narrow = LayoutState::with_viewport(600.0);
        assert_eq!(narrow.collapsed_width(), 0.0);
    }
}
