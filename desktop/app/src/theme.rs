use std::sync::atomic::{AtomicU8, Ordering};

use gpui::Rgba;

/// Modo de tema disponível em runtime. Dark é o padrão do clone.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum ThemeMode {
    #[default]
    Dark,
    Light,
}

impl ThemeMode {
    /// Índice de persistência (0 = dark, 1 = light).
    pub fn index(self) -> u8 {
        match self {
            ThemeMode::Dark => 0,
            ThemeMode::Light => 1,
        }
    }

    /// Restaura o modo a partir do índice persistido.
    pub fn from_index(index: u8) -> Self {
        match index {
            1 => ThemeMode::Light,
            _ => ThemeMode::Dark,
        }
    }

    /// O outro modo, para alternâncias.
    pub fn opposite(self) -> Self {
        match self {
            ThemeMode::Dark => ThemeMode::Light,
            ThemeMode::Light => ThemeMode::Dark,
        }
    }
}

/// Paleta completa do design system (ver `DESIGN-SPEC.md`, seção 1).
///
/// Todos os aliases das tabelas dark/light estão presentes como campos
/// públicos; os componentes leem sempre a paleta ativa via [`palette`].
#[derive(Clone, Copy, Debug)]
pub struct Palette {
    pub bg_base: Rgba,
    pub bg_layer_1: Rgba,
    pub bg_layer_2: Rgba,
    pub bg_layer_3: Rgba,
    pub bg_overlay: Rgba,
    pub card_fill: Rgba,
    pub card_fill_hover: Rgba,
    pub border_l1: Rgba,
    pub border_l2: Rgba,
    pub border_l3: Rgba,
    pub border_l4: Rgba,
    pub border_selected: Rgba,
    pub brand_primary: Rgba,
    pub brand_primary_hover: Rgba,
    pub label_on_color: Rgba,
    pub button_ghost_active: Rgba,
    pub button_ghost_hover: Rgba,
    pub button_elevated_fill: Rgba,
    pub button_elevated_hover: Rgba,
    pub button_elevated_active: Rgba,
    pub button_info_fill: Rgba,
    pub button_info_hover: Rgba,
    pub label_primary: Rgba,
    pub label_secondary: Rgba,
    pub label_tertiary: Rgba,
    pub label_caption: Rgba,
    pub interactive_bg_hover: Rgba,
    pub interactive_bg_active: Rgba,
    pub state_business_primary: Rgba,
    pub specific_bubble: Rgba,
    pub specific_bubble_highlight: Rgba,
    pub specific_input_major: Rgba,
    pub specific_sidebar_fill: Rgba,
    pub sidebar_nav_item_active: Rgba,
    pub session_active_bg: Rgba,
    pub session_active_hover: Rgba,
    pub session_active_fg: Rgba,
    pub session_active_meta: Rgba,
    pub session_active_dot: Rgba,
    pub specific_selector: Rgba,
    pub markdown_code_block: Rgba,
    pub surface_floating: Rgba,
    pub scrim: Rgba,
    pub tooltip_bg: Rgba,
    pub state_success: Rgba,
    pub state_warn: Rgba,
    pub state_error: Rgba,
    pub state_error_wash: Rgba,
    pub state_done: Rgba,
    pub approval_amber: Rgba,
    pub approval_amber_wash: Rgba,
    pub send_icon: Rgba,
    pub code_inline_bg: Rgba,
    pub accent_wash: Rgba,
    pub diff_add_bg: Rgba,
    pub diff_add_fg: Rgba,
    pub diff_del_bg: Rgba,
    pub diff_del_fg: Rgba,
}

/// Escala neutra "Warm Obsidian & Cream" comum aos tokens legados (hex RGB sem alfa).
pub mod neutral {
    pub const N00: u32 = 0xFFFFFF;
    pub const N50: u32 = 0xF5EFE6;
    pub const N55: u32 = 0xF7F3EC;
    pub const N60: u32 = 0xF2EDE4;
    pub const N75: u32 = 0xECE5D8;
    pub const N90: u32 = 0xE7DFD2;
    pub const N100: u32 = 0xE3DACB;
    pub const N150: u32 = 0xDED4C4;
    pub const N200: u32 = 0xD5CBB9;
    pub const N300: u32 = 0xC9C0B1;
    pub const N400: u32 = 0x9B9284;
    pub const N500: u32 = 0x888072;
    pub const N600: u32 = 0x787064;
    pub const N700: u32 = 0x524B41;
    pub const N750: u32 = 0x26231F;
    pub const N800: u32 = 0x24211D;
    pub const N850: u32 = 0x1A1815;
    pub const N875: u32 = 0x151412;
    pub const N900: u32 = 0x0E0D0C;
    pub const N950: u32 = 0x11100F;
    pub const N1000: u32 = 0x141311;
}

const DARK: Palette = Palette {
    bg_base: solid(0x11100F),
    bg_layer_1: solid(0x151412),
    bg_layer_2: solid(0x1A1815),
    bg_layer_3: solid(0x24211D),
    bg_overlay: solid(0x2B2722),
    card_fill: solid(0x151412),
    card_fill_hover: solid(0x1C1A17),
    border_l1: transparent(0xF2E4CB14),
    border_l2: transparent(0xF2E4CB26),
    border_l3: transparent(0xF2E4CB40),
    border_l4: transparent(0xF2E4CB66),
    border_selected: solid(0xF2E4CB),
    brand_primary: solid(0xF2E4CB),
    brand_primary_hover: solid(0xFAF0DC),
    label_on_color: solid(0x141311),
    button_ghost_active: solid(0x2A2723),
    button_ghost_hover: solid(0x332F2A),
    button_elevated_fill: solid(0x1C1A17),
    button_elevated_hover: solid(0x26231F),
    button_elevated_active: solid(0x171513),
    button_info_fill: solid(0xF2E4CB),
    button_info_hover: solid(0xFAF0DC),
    label_primary: solid(0xF5EFE6),
    label_secondary: solid(0xC9C0B1),
    label_tertiary: solid(0x9B9284),
    label_caption: solid(0x787064),
    interactive_bg_hover: transparent(0xF2E4CB12),
    interactive_bg_active: transparent(0xF2E4CB20),
    state_business_primary: solid(0xF2E4CB),
    specific_bubble: solid(0x151412),
    specific_bubble_highlight: solid(0x23201C),
    specific_input_major: solid(0x141311),
    specific_sidebar_fill: solid(0x0E0D0C),
    sidebar_nav_item_active: transparent(0xF2E4CB16),
    session_active_bg: solid(0x9D907E),
    session_active_hover: solid(0xA89B89),
    session_active_fg: solid(0x141311),
    session_active_meta: solid(0x2E2A24),
    session_active_dot: solid(0xFAF3E6),
    specific_selector: solid(0x161513),
    markdown_code_block: solid(0x141311),
    surface_floating: solid(0x181613),
    scrim: transparent(0x00000080),
    tooltip_bg: solid(0x26231F),
    state_success: solid(0x4ADE80),
    state_warn: solid(0xF59E0B),
    state_error: solid(0xF25A5A),
    state_error_wash: transparent(0xF25A5A24),
    state_done: solid(0xD8B480),
    approval_amber: solid(0xF7AD31),
    approval_amber_wash: transparent(0xF7AD311F),
    send_icon: solid(0x141311),
    code_inline_bg: transparent(0xF2E4CB14),
    accent_wash: transparent(0xF2E4CB1A),
    diff_add_bg: transparent(0x22C55E22),
    diff_add_fg: solid(0x4ADE80),
    diff_del_bg: transparent(0xF25A5A22),
    diff_del_fg: solid(0xF87171),
};

const LIGHT: Palette = Palette {
    bg_base: solid(0xFAF7F2),
    bg_layer_1: solid(0xF5F0E6),
    bg_layer_2: solid(0xECE5D8),
    bg_layer_3: solid(0xE2D9C9),
    bg_overlay: solid(0x958B7D),
    card_fill: solid(0xFFFFFF),
    card_fill_hover: solid(0xF7F3EC),
    border_l1: transparent(0x1C191610),
    border_l2: transparent(0x1C191620),
    border_l3: transparent(0x1C191632),
    border_l4: transparent(0x1C19164A),
    border_selected: solid(0x7A6348),
    brand_primary: solid(0x1C1916),
    brand_primary_hover: solid(0x332D27),
    label_on_color: solid(0xFAF7F2),
    button_ghost_active: solid(0xE2D9C9),
    button_ghost_hover: solid(0xD5CBB9),
    button_elevated_fill: solid(0xFFFFFF),
    button_elevated_hover: solid(0xF5F0E6),
    button_elevated_active: solid(0xECE5D8),
    button_info_fill: solid(0x1C1916),
    button_info_hover: solid(0x332D27),
    label_primary: solid(0x161412),
    label_secondary: solid(0x4F483E),
    label_tertiary: solid(0x756C5F),
    label_caption: solid(0x958B7D),
    interactive_bg_hover: transparent(0x1C19160E),
    interactive_bg_active: transparent(0x1C19161A),
    state_business_primary: solid(0x7A6348),
    specific_bubble: solid(0xF4EFE6),
    specific_bubble_highlight: solid(0xE3DACB),
    specific_input_major: solid(0xFFFFFF),
    specific_sidebar_fill: solid(0xF2EDE4),
    sidebar_nav_item_active: solid(0xE3DACB),
    session_active_bg: solid(0xE3DACB),
    session_active_hover: solid(0xDAD0BF),
    session_active_fg: solid(0x161412),
    session_active_meta: solid(0x5A5145),
    session_active_dot: solid(0x7A6348),
    specific_selector: solid(0xF4EFE6),
    markdown_code_block: solid(0xF4EFE6),
    surface_floating: solid(0xFFFFFF),
    scrim: transparent(0x14131148),
    tooltip_bg: solid(0x26231F),
    state_success: solid(0x22C55E),
    state_warn: solid(0xF59E0B),
    state_error: solid(0xF25A5A),
    state_error_wash: transparent(0xF25A5A18),
    state_done: solid(0x7A6348),
    approval_amber: solid(0xF7AD31),
    approval_amber_wash: transparent(0xF7AD311C),
    send_icon: solid(0xFAF7F2),
    code_inline_bg: transparent(0x1C191610),
    accent_wash: transparent(0x7A634818),
    diff_add_bg: transparent(0x22C55E1E),
    diff_add_fg: solid(0x15803D),
    diff_del_bg: transparent(0xF25A5A1C),
    diff_del_fg: solid(0xB91C1C),
};

/// Modo ativo: 0 = dark (padrão), 1 = light.
static MODE: AtomicU8 = AtomicU8::new(0);

/// Define o modo de tema em runtime (afeta a próxima renderização).
pub fn set_mode(mode: ThemeMode) {
    MODE.store(mode.index(), Ordering::Relaxed);
}

/// Modo de tema ativo.
pub fn mode() -> ThemeMode {
    ThemeMode::from_index(MODE.load(Ordering::Relaxed))
}

/// Alterna entre dark e light.
pub fn toggle_mode() {
    set_mode(mode().opposite());
}

/// Paleta ativa no momento.
pub fn palette() -> &'static Palette {
    match MODE.load(Ordering::Relaxed) {
        1 => &LIGHT,
        _ => &DARK,
    }
}

/// Alias curto de [`palette`].
pub fn current() -> &'static Palette {
    palette()
}

/// Alias curtíssimo usado pelos componentes de tela.
pub fn pal() -> &'static Palette {
    palette()
}

/// Cor sólida a partir de um hex RGB (const, usável em constantes de paleta).
pub const fn solid(hex: u32) -> Rgba {
    let [_, r, g, b] = hex.to_be_bytes();
    Rgba {
        r: r as f32 / 255.0,
        g: g as f32 / 255.0,
        b: b as f32 / 255.0,
        a: 1.0,
    }
}

/// Cor com alfa a partir de um hex RGBA (0xRRGGBBAA).
pub const fn transparent(hex: u32) -> Rgba {
    let [r, g, b, a] = hex.to_be_bytes();
    Rgba {
        r: r as f32 / 255.0,
        g: g as f32 / 255.0,
        b: b as f32 / 255.0,
        a: a as f32 / 255.0,
    }
}

/// Aplica um alfa a um hex RGB (compatibilidade com chamadas antigas).
pub fn with_alpha(hex: u32, alpha: f32) -> Rgba {
    Rgba {
        a: alpha,
        ..solid(hex)
    }
}

/// Aplica um alfa a uma cor existente.
pub fn alpha_of(base: Rgba, alpha: f32) -> Rgba {
    Rgba { a: alpha, ..base }
}

/// Aliases de compatibilidade com o código existente (tema dark).
///
/// Consumidores antigos continuam compilando com `solid(color::X)`; telas
/// novas devem preferir `theme::palette()` para respeitar a troca em runtime.
pub mod color {
    use super::neutral::*;

    /// Ação principal (brand-primary do dark: warm cream).
    pub const ACCENT: u32 = 0xF2E4CB;
    /// Texto sobre a ação principal.
    pub const ACCENT_INK: u32 = 0x141311;
    /// Fundo da janela.
    pub const CANVAS: u32 = 0x11100F;
    /// Barra lateral.
    pub const RAIL: u32 = 0x0E0D0C;
    /// Superfície de painéis (card-fill).
    pub const PANEL: u32 = 0x151412;
    /// Controles e campos (bg-layer-2).
    pub const CONTROL: u32 = 0x1A1815;
    /// Linha de um pixel (aproximação sólida de border-l4).
    pub const LINE: u32 = 0x3A342D;
    /// Texto principal.
    pub const INK: u32 = 0xF5EFE6;
    /// Texto secundário.
    pub const MUTED: u32 = 0x9B9284;
    /// Estado de sucesso.
    pub const READY: u32 = 0x4ADE80;
    /// Erro.
    pub const ERROR: u32 = 0xF25A5A;
    /// Superfície de ação destrutiva.
    pub const DANGER_SURFACE: u32 = 0x1A1815;

    /// Rampa de calor (do escuro ao claro).
    pub const HEAT_0: u32 = N800;
    pub const HEAT_1: u32 = N700;
    pub const HEAT_2: u32 = N600;
    pub const HEAT_3: u32 = N400;
    pub const HEAT_4: u32 = N300;

    /// Rampa dos gráficos (do claro ao escuro).
    pub const CHART_1: u32 = N400;
    pub const CHART_2: u32 = N600;
    pub const CHART_3: u32 = N700;
    pub const CHART_4: u32 = N750;

    // Aliases UPPER_SNAKE da DESIGN-SPEC (tema dark) para consumidores novos.
    pub const BG_BASE: u32 = 0x11100F;
    pub const BG_LAYER_1: u32 = 0x151412;
    pub const BG_LAYER_2: u32 = 0x1A1815;
    pub const BG_LAYER_3: u32 = 0x24211D;
    pub const BG_OVERLAY: u32 = 0x2B2722;
    pub const CARD_FILL: u32 = 0x151412;
    pub const CARD_FILL_HOVER: u32 = 0x1C1A17;
    /// Aproximação sólida de border-l1.
    pub const BORDER_L1: u32 = 0x24211D;
    /// Aproximação sólida de border-l2.
    pub const BORDER_L2: u32 = 0x322D27;
    /// Aproximação sólida de border-l3.
    pub const BORDER_L3: u32 = 0x463F36;
    /// Aproximação sólida de border-l4.
    pub const BORDER_L4: u32 = 0x62584B;
    pub const BORDER_SELECTED: u32 = 0xF2E4CB;
    pub const BRAND_PRIMARY: u32 = 0xF2E4CB;
    pub const BRAND_PRIMARY_HOVER: u32 = 0xFAF0DC;
    pub const LABEL_PRIMARY: u32 = 0xF5EFE6;
    pub const LABEL_SECONDARY: u32 = 0xC9C0B1;
    pub const LABEL_TERTIARY: u32 = 0x9B9284;
    pub const LABEL_CAPTION: u32 = 0x787064;
    pub const LABEL_ON_COLOR: u32 = 0x141311;
    pub const BUTTON_GHOST_ACTIVE: u32 = 0x2A2723;
    pub const BUTTON_GHOST_HOVER: u32 = 0x332F2A;
    pub const BUTTON_ELEVATED_FILL: u32 = 0x1C1A17;
    pub const INFO_FILL: u32 = 0xF2E4CB;
    pub const INFO_HOVER: u32 = 0xFAF0DC;
    pub const BUSINESS_PRIMARY: u32 = 0xF2E4CB;
    pub const BUBBLE: u32 = 0x151412;
    pub const BUBBLE_HIGHLIGHT: u32 = 0x23201C;
    pub const INPUT_MAJOR: u32 = 0x141311;
    pub const SIDEBAR_FILL: u32 = 0x0E0D0C;
    pub const SIDEBAR_NAV_ITEM_ACTIVE: u32 = 0x24211D;
    pub const NAV_ITEM_ACTIVE: u32 = 0x24211D;
    pub const SELECTOR: u32 = 0x161513;
    pub const MARKDOWN_CODE_BLOCK: u32 = 0x141311;
    pub const TOOLTIP_BG: u32 = 0x26231F;
    pub const SUCCESS: u32 = 0x4ADE80;
    pub const STATE_SUCCESS: u32 = 0x4ADE80;
    pub const WARN: u32 = 0xF59E0B;
    pub const STATE_WARN: u32 = 0xF59E0B;
    pub const DONE: u32 = 0xD8B480;
    pub const STATE_DONE: u32 = 0xD8B480;
    pub const STATE_ERROR: u32 = 0xF25A5A;
    pub const APPROVAL_AMBER: u32 = 0xF7AD31;

    // Aliases em RGBA (0xRRGGBBAA) para `gpui::rgba`.
    pub const BORDER_L1_RGBA: u32 = 0xF2E4CB14;
    pub const BORDER_L2_RGBA: u32 = 0xF2E4CB26;
    pub const BORDER_L3_RGBA: u32 = 0xF2E4CB40;
    pub const BORDER_L4_RGBA: u32 = 0xF2E4CB66;
    pub const HOVER_WASH_RGBA: u32 = 0xF2E4CB12;
    pub const APPROVAL_AMBER_STRIP_RGBA: u32 = 0xF7AD311F;
    pub const STATE_ERROR_WASH_RGBA: u32 = 0xF25A5A26;
}

/// Raios de canto do design system, em pixels.
pub mod radius {
    pub const XS: f32 = 4.0;
    pub const SM: f32 = 8.0;
    pub const MD: f32 = 12.0;
    pub const LG: f32 = 16.0;
    pub const XL: f32 = 20.0;
    /// Raio de painéis, cards do composer e settings.
    pub const PANEL: f32 = 28.0;
}

/// Tamanhos tipográficos do design system, em pixels.
pub mod type_size {
    /// Corpo 14px/24.
    pub const BODY: f32 = 14.0;
    /// Texto secundário 13px.
    pub const SECONDARY: f32 = 13.0;
    /// Caption 12px/20.
    pub const CAPTION: f32 = 12.0;
    /// H1 21px/30 (700).
    pub const H1: f32 = 21.0;
    /// H2 19px/28.
    pub const H2: f32 = 19.0;
    /// H3 18px/26.
    pub const H3: f32 = 18.0;
    /// H4 14px/24 (600).
    pub const H4: f32 = 14.0;
    /// Código em bloco 11px.
    pub const CODE: f32 = 11.0;
    /// Terminal 13px.
    pub const TERMINAL: f32 = 13.0;
    /// Abas 13px/16 (500).
    pub const TABS: f32 = 13.0;
    /// Marca 18px/24 (600), letter-spacing 0.04em.
    pub const BRAND: f32 = 18.0;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dark_e_padrao_e_paleta_respeita_o_modo() {
        assert_eq!(mode(), ThemeMode::Dark);
        assert_eq!(palette().bg_base, solid(0x11100F));
        set_mode(ThemeMode::Light);
        assert_eq!(mode(), ThemeMode::Light);
        assert_eq!(palette().bg_base, solid(0xFAF7F2));
        set_mode(ThemeMode::Dark);
    }

    #[test]
    fn toggle_alterna_os_dois_modos() {
        let antes = mode();
        toggle_mode();
        assert_eq!(mode(), antes.opposite());
        toggle_mode();
        assert_eq!(mode(), antes);
    }

    #[test]
    fn brand_primary_nao_e_azul() {
        for p in [DARK, LIGHT] {
            assert!(p.brand_primary.b <= p.brand_primary.r);
            assert!(p.state_business_primary.b <= p.state_business_primary.r);
        }
    }
}
