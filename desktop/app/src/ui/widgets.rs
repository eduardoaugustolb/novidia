use gpui::prelude::*;
use gpui::{Div, InteractiveElement, SharedString, Stateful, StatefulInteractiveElement, div, px};

use crate::theme::{ThemeMode, alpha_of, palette, palette_for, radius, type_size};

// ---------------------------------------------------------------------------
// Formatadores pt-BR
// ---------------------------------------------------------------------------

/// Formata um inteiro no padrão pt-BR (milhar com ponto).
pub fn number(value: i64) -> String {
    let digits = value.unsigned_abs().to_string();
    let mut formatted = String::with_capacity(digits.len() + digits.len() / 3);
    for (index, character) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index) % 3 == 0 {
            formatted.push('.');
        }
        formatted.push(character);
    }
    if value < 0 {
        format!("-{}", formatted)
    } else {
        formatted
    }
}

/// Formata bytes em B/KB/MB/GB legíveis.
pub fn bytes(value: i64) -> String {
    let value = value.max(0) as f64;
    if value < 1024.0 {
        format!("{} B", number(value as i64))
    } else if value < 1024.0 * 1024.0 {
        format!("{} KB", number((value / 1024.0) as i64))
    } else if value < 1024.0 * 1024.0 * 1024.0 {
        format!("{:.1} MB", value / 1024.0 / 1024.0)
    } else {
        format!("{:.2} GB", value / 1024.0 / 1024.0 / 1024.0)
    }
}

/// Formata uma porcentagem com vírgula decimal.
pub fn percent(value: f64) -> String {
    format!("{:.1}%", value).replace('.', ",")
}

/// Formata uma duração em milissegundos (ms, s ou min).
pub fn duration_ms(value: i64) -> String {
    if value <= 0 {
        "—".to_string()
    } else if value < 1000 {
        format!("{} ms", number(value))
    } else if value < 60_000 {
        format!("{:.1} s", (value as f64 / 100.0).round() / 10.0).replace('.', ",")
    } else {
        format!("{} min", value / 60_000)
    }
}

// ---------------------------------------------------------------------------
// Tons de estado
// ---------------------------------------------------------------------------

/// Tom semântico de estado, resolvido contra a paleta ativa.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Tone {
    /// Sucesso / conexão livre.
    Ready,
    /// Ocupado / ação em curso.
    Busy,
    /// Aguardando algo externo.
    Waiting,
    /// Neutro/apagado.
    Muted,
    /// Erro (sempre acompanhado de rótulo).
    Error,
    /// Informação de API/serviço.
    Api,
    /// Destaque de interação.
    Accent,
    /// Apagado ao máximo.
    Dim,
}

impl Tone {
    /// Cor do tom na paleta ativa.
    pub fn color(self) -> gpui::Rgba {
        let palette = palette();
        match self {
            Tone::Ready => palette.state_success,
            Tone::Busy => palette.state_business_primary,
            Tone::Waiting => palette.label_tertiary,
            Tone::Muted => palette.label_caption,
            Tone::Error => palette.state_error,
            Tone::Api => palette.label_tertiary,
            Tone::Accent => palette.label_secondary,
            Tone::Dim => palette.label_caption,
        }
    }
}

// ---------------------------------------------------------------------------
// Componentes
// ---------------------------------------------------------------------------

/// Dot de estado da spec: slot de 10px com núcleo de 6px.
pub fn state_dot(color: gpui::Rgba) -> Div {
    div()
        .size(px(10.))
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .child(div().size(px(6.)).rounded(px(3.)).bg(color))
}

/// Dimensões exatas do controle radio (16px com borda de 1px = área interna 14px;
/// núcleo de 6px => margem exata de 4px em todos os lados, sem arredondamento).
pub const RADIO_OUTER_PX: f32 = 16.0;
pub const RADIO_INNER_PX: f32 = 6.0;

/// Indicador circular de escolha única (`radio`) com núcleo perfeitamente centralizado.
pub fn radio_dot(selected: bool) -> Div {
    let p = palette();
    div()
        .size(px(RADIO_OUTER_PX))
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .rounded_full()
        .border_1()
        .border_color(if selected {
            p.state_business_primary
        } else {
            p.border_l3
        })
        .bg(if selected {
            alpha_of(p.state_business_primary, 0.16)
        } else {
            p.bg_layer_1
        })
        .when(selected, |this| {
            this.child(
                div()
                    .size(px(RADIO_INNER_PX))
                    .rounded_full()
                    .bg(p.state_business_primary),
            )
        })
}

/// Indicador quadrado de múltipla escolha (`checkbox`) com marca centralizada.
pub fn checkbox_box(selected: bool) -> Div {
    let p = palette();
    div()
        .size(px(RADIO_OUTER_PX))
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .rounded(px(4.))
        .border_1()
        .border_color(if selected {
            p.state_business_primary
        } else {
            p.border_l3
        })
        .bg(if selected {
            p.state_business_primary
        } else {
            p.bg_layer_1
        })
        .when(selected, |this| {
            this.child(
                div()
                    .text_size(px(10.))
                    .line_height(px(10.))
                    .font_weight(gpui::FontWeight::BOLD)
                    .text_color(p.label_on_color)
                    .child("✓"),
            )
        })
}

/// Badge/pill com ponto de estado e texto (a cor nunca substitui o rótulo).
pub fn badge(label: impl Into<SharedString>, tone: Tone) -> Div {
    div()
        .flex()
        .items_center()
        .gap(px(6.))
        .px(px(8.))
        .py(px(3.))
        .rounded(px(radius::XS))
        .bg(alpha_of(tone.color(), 0.14))
        .text_size(px(type_size::CAPTION))
        .text_color(tone.color())
        .child(state_dot(tone.color()))
        .child(label.into())
}

/// Painel (card) da spec: card-fill, raio 20, hairline border-l4.
pub fn panel(title: impl Into<SharedString>, subtitle: Option<SharedString>, content: Div) -> Div {
    let palette = palette();
    let mut head = div().flex().items_center().justify_between().gap(px(12.));
    let title = title.into();
    let titles = div().flex().flex_col().gap(px(2.)).child(
        div()
            .text_size(px(type_size::H3))
            .font_weight(gpui::FontWeight::SEMIBOLD)
            .text_color(palette.label_primary)
            .child(title),
    );
    if let Some(subtitle) = subtitle {
        head = head.child(
            titles.child(
                div()
                    .text_size(px(type_size::SECONDARY))
                    .text_color(palette.label_tertiary)
                    .child(subtitle),
            ),
        );
    } else {
        head = head.child(titles);
    }
    div()
        .flex()
        .flex_col()
        .gap(px(12.))
        .p(px(16.))
        .rounded(px(radius::XL))
        .border_1()
        .border_color(palette.border_l4)
        .bg(palette.card_fill)
        .child(head)
        .child(content)
}

/// Cartão de métrica: rótulo em caption e valor em H2.
pub fn metric(label: impl Into<SharedString>, value: impl Into<SharedString>) -> Div {
    let palette = palette();
    div()
        .flex()
        .flex_col()
        .gap(px(5.))
        .min_w(px(120.))
        .child(
            div()
                .text_size(px(type_size::CAPTION))
                .text_color(palette.label_caption)
                .child(label.into()),
        )
        .child(
            div()
                .text_size(px(type_size::H2))
                .font_weight(gpui::FontWeight::MEDIUM)
                .text_color(palette.label_primary)
                .child(value.into()),
        )
}

/// Variante visual de botão da spec.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ButtonVariant {
    /// Fundo brand-primary, texto label-on-color.
    Primary,
    /// Sem fundo nem borda; hover com wash interativo.
    Ghost,
    /// Fundo transparente com hairline border-l3.
    Outline,
    /// Ação azul (button-info), texto label-on-color.
    Info,
}

impl From<bool> for ButtonVariant {
    fn from(primary: bool) -> Self {
        if primary {
            ButtonVariant::Primary
        } else {
            ButtonVariant::Outline
        }
    }
}

/// Tamanho de botão da spec.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ButtonSize {
    /// 36px de altura, padding 0 14px, raio 12, 14px/22.
    Md,
    /// 28px de altura, padding 0 10px, raio 8, 12px/18.
    Sm,
}

impl ButtonSize {
    fn height(self) -> f32 {
        match self {
            ButtonSize::Md => 36.0,
            ButtonSize::Sm => 28.0,
        }
    }

    fn padding_x(self) -> f32 {
        match self {
            ButtonSize::Md => 14.0,
            ButtonSize::Sm => 10.0,
        }
    }

    fn radius(self) -> f32 {
        match self {
            ButtonSize::Md => radius::MD,
            ButtonSize::Sm => radius::SM,
        }
    }

    fn font(self) -> f32 {
        match self {
            ButtonSize::Md => type_size::BODY,
            ButtonSize::Sm => type_size::CAPTION,
        }
    }
}

/// Botão da spec (md por padrão). Aceita `bool` (primário?) ou
/// [`ButtonVariant`] diretamente, mantendo a compatibilidade com chamadas antigas.
pub fn button(
    label: impl Into<SharedString>,
    variant: impl Into<ButtonVariant>,
    on_click: impl Fn(&gpui::ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static,
) -> Stateful<Div> {
    styled_button(label, variant.into(), ButtonSize::Md, on_click)
}

/// Botão pequeno da spec (28px, raio 8).
pub fn button_small(
    label: impl Into<SharedString>,
    variant: impl Into<ButtonVariant>,
    on_click: impl Fn(&gpui::ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static,
) -> Stateful<Div> {
    styled_button(label, variant.into(), ButtonSize::Sm, on_click)
}

fn styled_button(
    label: impl Into<SharedString>,
    variant: ButtonVariant,
    size: ButtonSize,
    on_click: impl Fn(&gpui::ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static,
) -> Stateful<Div> {
    let palette = palette();
    let label_text: SharedString = label.into();
    let (background, hover, text) = match variant {
        ButtonVariant::Primary => (
            Some(palette.brand_primary),
            Some(palette.brand_primary_hover),
            palette.label_on_color,
        ),
        ButtonVariant::Ghost => (
            None,
            Some(palette.interactive_bg_hover),
            palette.label_primary,
        ),
        ButtonVariant::Outline => (
            None,
            Some(palette.interactive_bg_hover),
            palette.label_primary,
        ),
        ButtonVariant::Info => (
            Some(palette.button_info_fill),
            Some(palette.button_info_hover),
            palette.label_on_color,
        ),
    };
    let mut styled = div()
        .flex()
        .items_center()
        .justify_center()
        .gap(px(6.))
        .h(px(size.height()))
        .px(px(size.padding_x()))
        .rounded(px(size.radius()))
        .text_size(px(size.font()))
        .text_color(text)
        .cursor_pointer()
        .id(SharedString::from(format!(
            "widget-btn-{:?}-{}",
            size, label_text
        )))
        .active(|style| style.opacity(0.82))
        .on_click(on_click);
    if let Some(background) = background {
        styled = styled.bg(background);
    }
    if let Some(hover) = hover {
        styled = styled.hover(move |style| style.bg(hover));
    }
    if variant == ButtonVariant::Outline {
        styled = styled.border_1().border_color(palette.border_l3);
    }
    styled.child(label_text)
}

/// Botão circular de 32px (enviar, "+") sobre specific-selector.
pub fn circle_button(
    label: impl Into<SharedString>,
    on_click: impl Fn(&gpui::ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static,
) -> Stateful<Div> {
    let palette = palette();
    let label_text: SharedString = label.into();
    div()
        .size(px(32.))
        .flex()
        .items_center()
        .justify_center()
        .rounded_full()
        .bg(palette.specific_selector)
        .text_size(px(type_size::SECONDARY))
        .text_color(palette.label_primary)
        .cursor_pointer()
        .id(SharedString::from(format!("widget-circle-{}", label_text)))
        .hover(move |style| style.bg(palette.button_ghost_active))
        .active(|style| style.opacity(0.82))
        .on_click(on_click)
        .child(label_text)
}

/// Campo de entrada da spec: 32px, raio 12, fundo bg-layer-1, hairline
/// border-l4; com foco a borda fica azul.
pub fn input(content: Div, focused: bool) -> Div {
    let palette = palette();
    let border = if focused {
        palette.state_business_primary
    } else {
        palette.border_l4
    };
    div()
        .flex()
        .items_center()
        .h(px(32.))
        .px(px(8.))
        .rounded(px(radius::MD))
        .border_1()
        .border_color(border)
        .bg(palette.bg_layer_1)
        .child(content)
}

/// Switch da spec: 36×20, thumb 16, ligado = brand-primary.
pub fn switch(
    on: bool,
    on_toggle: impl Fn(&gpui::ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static,
) -> Stateful<Div> {
    let palette = palette();
    let track = if on {
        palette.brand_primary
    } else {
        palette.bg_layer_3
    };
    let thumb = if on {
        palette.label_on_color
    } else {
        palette.label_tertiary
    };
    div()
        .w(px(36.))
        .h(px(20.))
        .rounded_full()
        .bg(track)
        .flex()
        .items_center()
        .px(px(2.))
        .cursor_pointer()
        .id(if on {
            "widget-switch-on"
        } else {
            "widget-switch-off"
        })
        .active(|style| style.opacity(0.82))
        .on_click(on_toggle)
        .child(
            div()
                .size(px(16.))
                .rounded_full()
                .bg(thumb)
                .when(on, |thumb| thumb.ml_auto()),
        )
}

/// Linha de tabela com colunas de larguras relativas.
pub fn table_row(columns: Vec<Div>) -> Div {
    let mut row = div()
        .flex()
        .items_center()
        .gap(px(16.))
        .px(px(12.))
        .py(px(8.));
    for column in columns {
        row = row.child(column.flex_1());
    }
    row
}

/// Cabeçalho de tabela da spec: 13px/500 em label-secondary.
pub fn table_header(columns: Vec<&str>) -> Div {
    let mut row = div()
        .flex()
        .items_center()
        .gap(px(16.))
        .px(px(12.))
        .py(px(6.));
    for column in columns {
        row = row.child(
            div()
                .flex_1()
                .text_size(px(type_size::SECONDARY))
                .font_weight(gpui::FontWeight::MEDIUM)
                .text_color(palette().label_secondary)
                .child(column.to_string()),
        );
    }
    row
}

/// Célula de tabela em corpo 14px.
pub fn cell(text: impl Into<SharedString>) -> Div {
    div()
        .text_size(px(type_size::BODY))
        .text_color(palette().label_primary)
        .child(text.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formatadores_seguem_o_padrao_pt_br() {
        assert_eq!(number(1_234_567), "1.234.567");
        assert_eq!(number(-42), "-42");
        assert_eq!(bytes(2048), "2 KB");
        assert_eq!(percent(12.34), "12,3%");
        assert_eq!(duration_ms(1500), "1,5 s");
        assert_eq!(duration_ms(0), "—");
    }

    #[test]
    fn variantes_de_botao_aceitam_bool() {
        assert_eq!(ButtonVariant::from(true), ButtonVariant::Primary);
        assert_eq!(ButtonVariant::from(false), ButtonVariant::Outline);
    }

    #[test]
    fn tons_resolvem_na_paleta_ativa() {
        assert_eq!(Tone::Ready.color(), palette().state_success);
        assert_eq!(Tone::Error.color(), palette().state_error);
    }

    #[test]
    fn raios_da_spec_estao_definidos() {
        assert_eq!(radius::MD, 12.0);
        assert_eq!(radius::PANEL, 28.0);
        assert_eq!(type_size::BODY, 14.0);
    }

    #[test]
    fn radio_dot_centering_uses_even_margin() {
        // Borda de 1px de cada lado => área interna = RADIO_OUTER_PX - 2.0
        let inner_box = RADIO_OUTER_PX - 2.0;
        let remaining = inner_box - RADIO_INNER_PX;
        assert_eq!(remaining % 2.0, 0.0);
        assert_eq!(remaining / 2.0, 4.0);
    }
}

pub fn icon_tooltip(
    button: gpui::Stateful<gpui::Div>,
    id: impl Into<gpui::SharedString>,
    label: &'static str,
    cx: &gpui::Context<crate::app::Playground>,
) -> gpui::Stateful<gpui::Div> {
    let id = id.into();
    button.on_hover(cx.listener(move |app, hovered: &bool, window, cx| {
        if *hovered {
            app.tooltip = Some((id.clone(), label, None));
            let target = id.clone();
            app.tooltip_task = Some(cx.spawn_in(window, async move |this, cx| {
                gpui::Timer::after(std::time::Duration::from_millis(1500)).await;
                let _ = cx.update(|window, app_cx| {
                    let _ = this.update(app_cx, |app, cx| {
                        if let Some((id, _, position)) = &mut app.tooltip
                            && *id == target
                        {
                            *position = Some(window.mouse_position());
                            cx.notify();
                        }
                    });
                });
            }));
            cx.notify();
        } else if app
            .tooltip
            .as_ref()
            .is_some_and(|(target, _, _)| *target == id)
        {
            app.tooltip_task = None;
            app.tooltip = None;
            cx.notify();
        }
    }))
}

pub fn theme_swatch(mode: ThemeMode) -> Div {
    let colors = palette_for(mode);
    div()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(14.))
        .rounded_full()
        .bg(colors.bg_base)
        .border_1()
        .border_color(palette().border_l3)
        .child(div().size(px(6.)).rounded_full().bg(colors.brand_primary))
}
