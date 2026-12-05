use gpui::{Rgba, rgb, rgba};

/// Tokens da identidade NOVIDIA (ver `DESIGN.md` e `brand/README.md`).
///
/// Uso apenas de branco, cinza e preto: o carvão domina, o branco fica nas
/// áreas de leitura e o cinza claro marca o pivô, o foco e a ação principal.
pub mod color {
    /// Pivô, foco e ação principal.
    pub const ACCENT: u32 = 0xc6c6c6;
    /// Texto sobre cinza claro.
    pub const ACCENT_INK: u32 = 0x1a1a1a;
    /// Fundo da janela.
    pub const CANVAS: u32 = 0x171717;
    /// Barra lateral.
    pub const RAIL: u32 = 0x1b1b1b;
    /// Superfície de painéis.
    pub const PANEL: u32 = 0x202020;
    /// Controles e campos.
    pub const CONTROL: u32 = 0x292929;
    /// Linhas de um pixel.
    pub const LINE: u32 = 0x3b3b3b;
    /// Texto principal.
    pub const INK: u32 = 0xf2f2f2;
    /// Texto secundário.
    pub const MUTED: u32 = 0xababab;
    /// Conexão livre.
    pub const READY: u32 = 0xd4d4d4;
    /// Erro (sempre acompanhado de rótulo).
    pub const ERROR: u32 = 0xf2f2f2;
    /// Superfície destrutiva.
    pub const DANGER_SURFACE: u32 = 0x383838;

    /// Rampa do calendário, do cinza escuro ao claro.
    pub const HEAT_0: u32 = 0x353535;
    pub const HEAT_1: u32 = 0x595959;
    pub const HEAT_2: u32 = 0x7d7d7d;
    pub const HEAT_3: u32 = 0xa1a1a1;
    pub const HEAT_4: u32 = 0xc6c6c6;

    /// Rampa dos gráficos.
    pub const CHART_1: u32 = 0xc6c6c6;
    pub const CHART_2: u32 = 0xa1a1a1;
    pub const CHART_3: u32 = 0x7d7d7d;
    pub const CHART_4: u32 = 0x595959;

    /// Prévias de mascote, separadas por tom e silhueta.
    pub const MASCOT_MINT: u32 = 0xd9d9d9;
    pub const MASCOT_BLUE: u32 = 0xbebebe;
    pub const MASCOT_PEACH: u32 = 0xa8a8a8;
    pub const MASCOT_LILAC: u32 = 0x909090;
}

/// Monograma ASCII da marca, usado junto ao nome na navegação.
pub const SYMBOL_ASCII: &str = "##      .##\n###     :##\n#/#:    :##\n# /#;   :##\n#  /#+  :##\n#   /#+ :##\n#    /#&:##\n#     /#@##\n#      .###";

pub fn solid(hex: u32) -> Rgba {
    rgb(hex)
}

pub fn transparent(hex: u32) -> Rgba {
    rgba(hex)
}

/// Cor sólida com transparência.
pub fn with_alpha(hex: u32, alpha: f32) -> Rgba {
    let base = rgb(hex);
    Rgba { a: alpha, ..base }
}

/// Raios de canto usados no painel web, em pixels.
pub mod radius {
    pub const CELL: f32 = 3.0;
    pub const ROW: f32 = 7.0;
    pub const CONTROL: f32 = 8.0;
    pub const MENU: f32 = 9.0;
    pub const PANEL: f32 = 13.0;
    pub const DIALOG: f32 = 15.0;
}
