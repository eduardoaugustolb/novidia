use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::{Arc, LazyLock};

use gpui::{Image, ImageFormat, ImageSource, Rgba};

/// Bytes embutidos da gravura oficial da marca (`brand/engraving.png`).
pub const ENGRAVING_PNG_BYTES: &[u8] = include_bytes!("../../../brand/engraving.png");

static ENGRAVING_IMAGE: LazyLock<Arc<Image>> = LazyLock::new(|| {
    Arc::new(Image::from_bytes(
        ImageFormat::Png,
        ENGRAVING_PNG_BYTES.to_vec(),
    ))
});

/// Retorna a instância compartilhada da imagem embutida `brand/engraving.png`.
pub fn engraving_image() -> Arc<Image> {
    Arc::clone(&ENGRAVING_IMAGE)
}

/// Retorna o `ImageSource` pronto para `gpui::img(...)` com `brand/engraving.png`.
pub fn engraving_image_source() -> ImageSource {
    ImageSource::Image(engraving_image())
}

/// Modo de tema disponível em runtime. O tema escuro é o padrão.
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

/// Paleta Novidia. O tema escuro segue brand/README.md e DESIGN.md.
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

/// Escala neutra comum aos tokens legados (hex RGB sem alfa).
pub mod neutral {
    pub const N00: u32 = 0xFFFFFF;
    pub const N50: u32 = 0xEDEDED;
    pub const N55: u32 = 0xE2E2E2;
    pub const N60: u32 = 0xD4D4D4;
    pub const N75: u32 = 0xC4C4C4;
    pub const N90: u32 = 0xB4B4B4;
    pub const N100: u32 = 0xA8A8A8;
    pub const N150: u32 = 0x9A9A9A;
    pub const N200: u32 = 0x8A8A8A;
    pub const N300: u32 = 0x7E7E7E;
    pub const N400: u32 = 0x6E6E6E;
    pub const N500: u32 = 0x5A5A5A;
    pub const N600: u32 = 0x484848;
    pub const N700: u32 = 0x323232;
    pub const N750: u32 = 0x252525;
    pub const N800: u32 = 0x1E1E1E;
    pub const N850: u32 = 0x161616;
    pub const N875: u32 = 0x141414;
    pub const N900: u32 = 0x121212;
    pub const N950: u32 = 0x0D0D0D;
    pub const N1000: u32 = 0x090909;
}

const DARK: Palette = Palette {
    bg_base: solid(0x171717),
    bg_layer_1: solid(0x202020),
    bg_layer_2: solid(0x292929),
    bg_layer_3: solid(0x333333),
    bg_overlay: solid(0x3B3B3B),
    card_fill: solid(0x202020),
    card_fill_hover: solid(0x292929),
    border_l1: transparent(0xF2F2F20F),
    border_l2: transparent(0xF2F2F217),
    border_l3: transparent(0xF2F2F21F),
    border_l4: transparent(0xF2F2F22E),
    border_selected: solid(0xC6C6C6),
    brand_primary: solid(0xC6C6C6),
    brand_primary_hover: solid(0xF2F2F2),
    label_on_color: solid(0x1A1A1A),
    button_ghost_active: solid(0x333333),
    button_ghost_hover: solid(0x292929),
    button_elevated_fill: solid(0x202020),
    button_elevated_hover: solid(0x292929),
    button_elevated_active: solid(0x1B1B1B),
    button_info_fill: solid(0xC6C6C6),
    button_info_hover: solid(0xF2F2F2),
    label_primary: solid(0xF2F2F2),
    label_secondary: solid(0xABABAB),
    label_tertiary: solid(0xA1A1A1),
    label_caption: solid(0xA1A1A1),
    interactive_bg_hover: transparent(0xF2F2F20D),
    interactive_bg_active: transparent(0xF2F2F217),
    state_business_primary: solid(0xC6C6C6),
    specific_bubble: solid(0x292929),
    specific_bubble_highlight: solid(0x292929),
    specific_input_major: solid(0x202020),
    specific_sidebar_fill: solid(0x1B1B1B),
    sidebar_nav_item_active: solid(0x292929),
    session_active_bg: solid(0x292929),
    session_active_hover: solid(0x333333),
    session_active_fg: solid(0xF2F2F2),
    session_active_meta: solid(0xABABAB),
    session_active_dot: solid(0xC6C6C6),
    specific_selector: solid(0x202020),
    markdown_code_block: solid(0x1B1B1B),
    surface_floating: solid(0x292929),
    scrim: transparent(0x00000099),
    tooltip_bg: solid(0x292929),
    state_success: solid(0x91B99B),
    state_warn: solid(0xD9B478),
    state_error: solid(0xFDA29B),
    state_error_wash: transparent(0xFDA29B24),
    state_done: solid(0x91B99B),
    approval_amber: solid(0xD9B478),
    approval_amber_wash: transparent(0xD9B4781F),
    send_icon: solid(0x1A1A1A),
    code_inline_bg: transparent(0xF2F2F212),
    accent_wash: transparent(0xC6C6C61F),
    diff_add_bg: transparent(0x91B99B22),
    diff_add_fg: solid(0x91B99B),
    diff_del_bg: transparent(0xFDA29B22),
    diff_del_fg: solid(0xFDA29B),
};

const LIGHT: Palette = Palette {
    bg_base: solid(0xF2F2F2),
    bg_layer_1: solid(0xEDEDED),
    bg_layer_2: solid(0xE5E5E5),
    bg_layer_3: solid(0xDDDDDD),
    bg_overlay: solid(0x595959),
    card_fill: solid(0xFFFFFF),
    card_fill_hover: solid(0xF2F2F2),
    border_l1: transparent(0x1A1A1A10),
    border_l2: transparent(0x1A1A1A20),
    border_l3: transparent(0x1A1A1A32),
    border_l4: transparent(0x1A1A1A4A),
    border_selected: solid(0x4A4A4A),
    brand_primary: solid(0x1A1A1A),
    brand_primary_hover: solid(0x333333),
    label_on_color: solid(0xF2F2F2),
    button_ghost_active: solid(0xDDDDDD),
    button_ghost_hover: solid(0xE5E5E5),
    button_elevated_fill: solid(0xFFFFFF),
    button_elevated_hover: solid(0xEDEDED),
    button_elevated_active: solid(0xE5E5E5),
    button_info_fill: solid(0x1A1A1A),
    button_info_hover: solid(0x333333),
    label_primary: solid(0x1A1A1A),
    label_secondary: solid(0x454545),
    label_tertiary: solid(0x555555),
    label_caption: solid(0x595959),
    interactive_bg_hover: transparent(0x1A1A1A0E),
    interactive_bg_active: transparent(0x1A1A1A1A),
    state_business_primary: solid(0x4A4A4A),
    specific_bubble: solid(0xEDEDED),
    specific_bubble_highlight: solid(0xE0E0E0),
    specific_input_major: solid(0xFFFFFF),
    specific_sidebar_fill: solid(0xEAEAEA),
    sidebar_nav_item_active: solid(0xE0E0E0),
    session_active_bg: solid(0xE0E0E0),
    session_active_hover: solid(0xD6D6D6),
    session_active_fg: solid(0x1A1A1A),
    session_active_meta: solid(0x454545),
    session_active_dot: solid(0x4A4A4A),
    specific_selector: solid(0xEDEDED),
    markdown_code_block: solid(0xEDEDED),
    surface_floating: solid(0xFFFFFF),
    scrim: transparent(0x17171748),
    tooltip_bg: solid(0x262626),
    state_success: solid(0x24643D),
    state_warn: solid(0x79520D),
    state_error: solid(0xA12628),
    state_error_wash: transparent(0xA1262818),
    state_done: solid(0x24643D),
    approval_amber: solid(0x79520D),
    approval_amber_wash: transparent(0x79520D1C),
    send_icon: solid(0xF2F2F2),
    code_inline_bg: transparent(0x1A1A1A10),
    accent_wash: transparent(0x4A4A4A18),
    diff_add_bg: transparent(0x24643D1E),
    diff_add_fg: solid(0x24643D),
    diff_del_bg: transparent(0xA126281C),
    diff_del_fg: solid(0xA12628),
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
    palette_for(mode())
}

pub fn palette_for(mode: ThemeMode) -> &'static Palette {
    match mode {
        ThemeMode::Dark => &DARK,
        ThemeMode::Light => &LIGHT,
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

/// Aliases de compatibilidade com o tema escuro.
pub mod color {
    use super::neutral::*;

    pub const ACCENT: u32 = 0xC6C6C6;
    pub const ACCENT_INK: u32 = 0x1A1A1A;
    pub const CANVAS: u32 = 0x171717;
    pub const RAIL: u32 = 0x1B1B1B;
    pub const PANEL: u32 = 0x202020;
    pub const CONTROL: u32 = 0x292929;
    pub const LINE: u32 = 0x3B3B3B;
    pub const INK: u32 = 0xF2F2F2;
    pub const MUTED: u32 = 0xABABAB;
    pub const READY: u32 = 0x91B99B;
    pub const ERROR: u32 = 0xFDA29B;
    pub const DANGER_SURFACE: u32 = 0x383838;

    pub const HEAT_0: u32 = N800;
    pub const HEAT_1: u32 = N700;
    pub const HEAT_2: u32 = N600;
    pub const HEAT_3: u32 = N400;
    pub const HEAT_4: u32 = N300;

    pub const CHART_1: u32 = N400;
    pub const CHART_2: u32 = N600;
    pub const CHART_3: u32 = N700;
    pub const CHART_4: u32 = N750;

    pub const BG_BASE: u32 = 0x171717;
    pub const BG_LAYER_1: u32 = 0x202020;
    pub const BG_LAYER_2: u32 = 0x292929;
    pub const BG_LAYER_3: u32 = 0x333333;
    pub const BG_OVERLAY: u32 = 0x3B3B3B;
    pub const CARD_FILL: u32 = 0x202020;
    pub const CARD_FILL_HOVER: u32 = 0x292929;
    pub const BORDER_L1: u32 = 0x292929;
    pub const BORDER_L2: u32 = 0x262626;
    pub const BORDER_L3: u32 = 0x303030;
    pub const BORDER_L4: u32 = 0x424242;
    pub const BORDER_SELECTED: u32 = 0xC6C6C6;
    pub const BRAND_PRIMARY: u32 = 0xC6C6C6;
    pub const BRAND_PRIMARY_HOVER: u32 = 0xF2F2F2;
    pub const LABEL_PRIMARY: u32 = 0xF2F2F2;
    pub const LABEL_SECONDARY: u32 = 0xABABAB;
    pub const LABEL_TERTIARY: u32 = 0xA1A1A1;
    pub const LABEL_CAPTION: u32 = 0xA1A1A1;
    pub const LABEL_ON_COLOR: u32 = 0x1A1A1A;
    pub const BUTTON_GHOST_ACTIVE: u32 = 0x333333;
    pub const BUTTON_GHOST_HOVER: u32 = 0x292929;
    pub const BUTTON_ELEVATED_FILL: u32 = 0x202020;
    pub const INFO_FILL: u32 = 0xC6C6C6;
    pub const INFO_HOVER: u32 = 0xF2F2F2;
    pub const BUSINESS_PRIMARY: u32 = 0xC6C6C6;
    pub const BUBBLE: u32 = 0x202020;
    pub const BUBBLE_HIGHLIGHT: u32 = 0x292929;
    pub const INPUT_MAJOR: u32 = 0x202020;
    pub const SIDEBAR_FILL: u32 = 0x1B1B1B;
    pub const SIDEBAR_NAV_ITEM_ACTIVE: u32 = 0x292929;
    pub const NAV_ITEM_ACTIVE: u32 = 0x292929;
    pub const SELECTOR: u32 = 0x202020;
    pub const MARKDOWN_CODE_BLOCK: u32 = 0x1B1B1B;
    pub const TOOLTIP_BG: u32 = 0x292929;
    pub const SUCCESS: u32 = 0x91B99B;
    pub const STATE_SUCCESS: u32 = 0x91B99B;
    pub const WARN: u32 = 0xD9B478;
    pub const STATE_WARN: u32 = 0xD9B478;
    pub const DONE: u32 = 0x91B99B;
    pub const STATE_DONE: u32 = 0x91B99B;
    pub const STATE_ERROR: u32 = 0xFDA29B;
    pub const APPROVAL_AMBER: u32 = 0xD9B478;

    pub const BORDER_L1_RGBA: u32 = 0xF2F2F20F;
    pub const BORDER_L2_RGBA: u32 = 0xF2F2F217;
    pub const BORDER_L3_RGBA: u32 = 0xF2F2F21F;
    pub const BORDER_L4_RGBA: u32 = 0xF2F2F22E;
    pub const HOVER_WASH_RGBA: u32 = 0xF2F2F20D;
    pub const APPROVAL_AMBER_STRIP_RGBA: u32 = 0xD9B4781F;
    pub const STATE_ERROR_WASH_RGBA: u32 = 0xFDA29B24;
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
    fn temas_usam_a_paleta_da_marca() {
        assert_eq!(ThemeMode::default(), ThemeMode::Dark);
        let dark = palette_for(ThemeMode::Dark);
        for (color, hex) in [
            (dark.bg_base, 0x171717),
            (dark.bg_layer_1, 0x202020),
            (dark.label_primary, 0xF2F2F2),
            (dark.label_secondary, 0xABABAB),
            (dark.brand_primary, 0xC6C6C6),
            (dark.label_on_color, 0x1A1A1A),
        ] {
            assert_eq!(color, solid(hex));
        }
        assert_eq!(palette_for(ThemeMode::Light).bg_base, dark.label_primary);
        assert_eq!(dark.brand_primary, solid(color::ACCENT));
        assert_eq!(dark.state_business_primary, solid(color::BUSINESS_PRIMARY));
    }

    #[test]
    fn contraste_do_texto_e_do_foco_nos_dois_temas() {
        fn luminance(color: Rgba) -> f32 {
            let linear = |channel: f32| {
                if channel <= 0.04045 {
                    channel / 12.92
                } else {
                    ((channel + 0.055) / 1.055).powf(2.4)
                }
            };
            linear(color.r) * 0.2126 + linear(color.g) * 0.7152 + linear(color.b) * 0.0722
        }

        for mode in [ThemeMode::Dark, ThemeMode::Light] {
            let p = palette_for(mode);
            for (label, foreground, background, minimum) in [
                ("texto principal", p.label_primary, p.bg_base, 4.5),
                (
                    "texto secundário",
                    p.label_secondary,
                    p.specific_sidebar_fill,
                    4.5,
                ),
                ("placeholder", p.label_caption, p.specific_input_major, 4.5),
                (
                    "metadados da sessão",
                    p.session_active_meta,
                    p.session_active_hover,
                    4.5,
                ),
                ("ícone de envio", p.send_icon, p.brand_primary, 4.5),
                (
                    "foco do compositor",
                    p.border_selected,
                    p.specific_input_major,
                    3.0,
                ),
            ] {
                let a = luminance(foreground);
                let b = luminance(background);
                let ratio = (a.max(b) + 0.05) / (a.min(b) + 0.05);
                assert!(
                    ratio >= minimum,
                    "{mode:?}: {label} {ratio:.2}:1 < {minimum}:1"
                );
            }
        }
    }

    #[test]
    fn embedded_engraving_asset_is_valid_png() {
        assert!(ENGRAVING_PNG_BYTES.starts_with(b"\x89PNG\r\n\x1a\n"));
        assert!(matches!(engraving_image_source(), ImageSource::Image(_)));
    }
}
