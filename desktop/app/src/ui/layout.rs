/// Estado de layout do frame: preferências de coluna e painel direito.
///
/// Espelha a store de layout do harness original: a largura da barra lateral
/// **é** sua preferência, a largura do painel direito persiste entre resizes e
/// fechamentos, e as concessões responsivas nunca reescrevem as preferências.
use serde::{Deserialize, Serialize};

use crate::ui::frame::{
    CENTER_MIN, RIGHTBAR_DEFAULT_RATIO, RIGHTBAR_MAX_RATIO, RIGHTBAR_MIN, SIDEBAR_AUTO_COLLAPSE,
    SIDEBAR_COLLAPSED, SIDEBAR_DEFAULT, SIDEBAR_DRAWER_BREAKPOINT, SIDEBAR_MAX, SIDEBAR_MIN,
    clamp_width,
};

/// Tokens de layout compartilhados entre todas as telas para alinhamento uniforme.
pub const HEADER_H: f32 = 44.0;
pub const SIDEBAR_W: f32 = 248.0;
pub const PAGE_PAD_X: f32 = 24.0;
pub const PAGE_PAD_Y: f32 = 20.0;
pub const CARD_PAD: f32 = 16.0;
pub const SECTION_GAP: f32 = 16.0;

fn default_true() -> bool {
    true
}

/// Preferências e medições do frame.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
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
    /// Índice do modo de tema persistido junto do layout (0 = dark, 1 = light).
    #[serde(default)]
    pub theme_mode: u8,
    /// Densidade das listas (0 = Padrão, 1 = Compacta, 2 = Confortável).
    #[serde(default)]
    pub density: u8,
    /// Se `Enter` envia a mensagem no compositor (`Shift+Enter` insere nova linha).
    #[serde(default = "default_true")]
    pub enter_to_send: bool,
    /// Mantém blocos de raciocínio e atividade expandidos por padrão na timeline.
    #[serde(default)]
    pub verbose_timeline: bool,
    /// Modo de planejamento ativo no compositor.
    #[serde(default)]
    pub plan_mode: bool,
    /// Sessões fixadas no topo do navegador lateral.
    #[serde(default)]
    pub pinned_sessions: Vec<String>,
    /// Sessões arquivadas no navegador lateral.
    #[serde(default)]
    pub archived_sessions: Vec<String>,
    /// Exibe sessões arquivadas na lista lateral.
    #[serde(default)]
    pub show_archived: bool,
    /// Indica se o usuário já concluiu o onboarding inicial.
    #[serde(default)]
    pub onboarding_completed: bool,
    /// Marca interna: há mudanças não persistidas em disco.
    #[serde(skip)]
    pub dirty: bool,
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
            theme_mode: 0,
            density: 0,
            enter_to_send: true,
            verbose_timeline: false,
            plan_mode: false,
            pinned_sessions: Vec::new(),
            archived_sessions: Vec::new(),
            show_archived: false,
            onboarding_completed: false,
            dirty: false,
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
        self.dirty = true;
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
        self.dirty = true;
    }

    /// Define a largura preferida do painel direito.
    pub fn set_rightbar(&mut self, width: f32) {
        self.rightbar_instant = false;
        let max = (self.viewport_width * RIGHTBAR_MAX_RATIO).max(RIGHTBAR_MIN);
        self.rightbar = Some(clamp_width(width, RIGHTBAR_MIN, max));
        self.dirty = true;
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
        self.dirty = true;
    }

    /// Fecha o painel direito.
    pub fn close_rightbar(&mut self) {
        if self.rightbar_shown {
            self.rightbar_instant = self.rightbar_fullscreen;
        }
        self.rightbar_shown = false;
        self.rightbar_track = false;
        self.rightbar_fullscreen = false;
        self.dirty = true;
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

    /// Indica se uma sessão está fixada.
    pub fn is_session_pinned(&self, id: &str) -> bool {
        self.pinned_sessions.iter().any(|item| item == id)
    }

    /// Alterna a fixação de uma sessão (remove dos arquivados ao fixar).
    pub fn toggle_pin_session(&mut self, id: &str) {
        if let Some(pos) = self.pinned_sessions.iter().position(|item| item == id) {
            self.pinned_sessions.remove(pos);
        } else {
            self.pinned_sessions.push(id.to_string());
            self.archived_sessions.retain(|item| item != id);
        }
        self.dirty = true;
    }

    /// Indica se uma sessão está arquivada.
    pub fn is_session_archived(&self, id: &str) -> bool {
        self.archived_sessions.iter().any(|item| item == id)
    }

    /// Alterna o arquivamento de uma sessão (remove dos fixados ao arquivar).
    pub fn toggle_archive_session(&mut self, id: &str) {
        if let Some(pos) = self.archived_sessions.iter().position(|item| item == id) {
            self.archived_sessions.remove(pos);
        } else {
            self.archived_sessions.push(id.to_string());
            self.pinned_sessions.retain(|item| item != id);
        }
        self.dirty = true;
    }

    /// Define a densidade das listas (0 = Padrão, 1 = Compacta, 2 = Confortável).
    pub fn set_density(&mut self, density: u8) {
        self.density = density.min(2);
        self.dirty = true;
    }

    /// Alterna o comportamento de envio com Enter.
    pub fn toggle_enter_to_send(&mut self) {
        self.enter_to_send = !self.enter_to_send;
        self.dirty = true;
    }

    /// Define explicitamente o comportamento de envio com Enter.
    pub fn set_enter_to_send(&mut self, value: bool) {
        self.enter_to_send = value;
        self.dirty = true;
    }

    /// Marca o onboarding inicial como concluído e agenda persistência.
    pub fn complete_onboarding(&mut self) {
        self.onboarding_completed = true;
        self.dirty = true;
    }

    /// Alterna a exibição expandida padrão de raciocínio e ferramentas.
    pub fn toggle_verbose_timeline(&mut self) {
        self.verbose_timeline = !self.verbose_timeline;
        self.dirty = true;
    }

    /// Alterna o modo plano no compositor.
    pub fn toggle_plan_mode(&mut self) {
        self.plan_mode = !self.plan_mode;
        self.dirty = true;
    }

    /// Altura da row de sessão na sidebar conforme a densidade escolhida.
    pub fn session_row_height(&self) -> f32 {
        match self.density {
            1 => 32.0,
            2 => 44.0,
            _ => 36.0,
        }
    }

    /// Caminho do arquivo de persistência (`$IVVO_HOME/layout.json`).
    fn persist_path() -> Option<std::path::PathBuf> {
        if let Some(home) = ivvo_paths::var_os("IVVO_HOME") {
            return Some(std::path::PathBuf::from(home).join("layout.json"));
        }
        let base = std::env::var_os("XDG_STATE_HOME")
            .map(std::path::PathBuf::from)
            .or_else(|| {
                std::env::var_os("HOME")
                    .map(|home| std::path::PathBuf::from(home).join(".local/state"))
            })?;
        Some(ivvo_paths::state_dir(&base).join("layout.json"))
    }

    /// Restaura o layout salvo em disco, se houver e for válido.
    pub fn load() -> Option<Self> {
        let raw = std::fs::read_to_string(Self::persist_path()?).ok()?;
        match serde_json::from_str::<LayoutState>(&raw) {
            Ok(mut layout) => {
                layout.dirty = false;
                Some(layout)
            }
            Err(_) => None,
        }
    }

    /// Grava o layout em disco quando há mudanças não persistidas.
    pub fn persist(&mut self) {
        if !self.dirty {
            return;
        }
        self.dirty = false;
        let Some(path) = Self::persist_path() else {
            return;
        };
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        if let Ok(json) = serde_json::to_string(self) {
            let _ = std::fs::write(&path, json);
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
    fn onboarding_defaults_to_false_and_completes() {
        let mut layout = LayoutState::default();
        assert!(!layout.onboarding_completed);
        layout.complete_onboarding();
        assert!(layout.onboarding_completed);
        assert!(layout.dirty);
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

    #[test]
    fn theme_mode_round_trips_through_the_layout_file() {
        let mut layout = LayoutState::default();
        assert_eq!(layout.theme_mode, 0);
        layout.theme_mode = 1;
        let json = serde_json::to_string(&layout).expect("serializa o layout");
        let restored: LayoutState = serde_json::from_str(&json).expect("desserializa o layout");
        assert_eq!(restored.theme_mode, 1);
    }

    #[test]
    fn legacy_layout_json_deserializes_with_defaults() {
        let legacy = r#"{
            "sidebar": 280.0,
            "viewport_width": 1280.0,
            "narrow_expanded": false,
            "rightbar": null,
            "rightbar_shown": false,
            "rightbar_track": false,
            "rightbar_fullscreen": false,
            "rightbar_instant": false,
            "theme_mode": 1
        }"#;
        let restored: LayoutState =
            serde_json::from_str(legacy).expect("desserializa layout legado");
        assert_eq!(restored.theme_mode, 1);
        assert_eq!(restored.density, 0);
        assert!(restored.enter_to_send);
        assert!(!restored.verbose_timeline);
        assert!(!restored.plan_mode);
        assert!(restored.pinned_sessions.is_empty());
        assert!(restored.archived_sessions.is_empty());
        assert!(!restored.show_archived);
        assert_eq!(restored.session_row_height(), 36.0);
    }

    #[test]
    fn pin_and_archive_are_mutually_exclusive() {
        let mut layout = LayoutState::default();
        layout.toggle_pin_session("s1");
        assert!(layout.is_session_pinned("s1"));
        assert!(!layout.is_session_archived("s1"));
        assert!(layout.dirty);

        layout.toggle_archive_session("s1");
        assert!(!layout.is_session_pinned("s1"));
        assert!(layout.is_session_archived("s1"));

        layout.toggle_pin_session("s1");
        assert!(layout.is_session_pinned("s1"));
        assert!(!layout.is_session_archived("s1"));

        layout.toggle_pin_session("s1");
        assert!(!layout.is_session_pinned("s1"));
    }

    #[test]
    fn density_controls_session_row_height() {
        let mut layout = LayoutState::default();
        assert_eq!(layout.session_row_height(), 36.0);
        layout.set_density(1);
        assert_eq!(layout.session_row_height(), 32.0);
        layout.set_density(2);
        assert_eq!(layout.session_row_height(), 44.0);
        layout.set_density(99);
        assert_eq!(layout.density, 2);
    }
}
