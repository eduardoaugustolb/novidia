use gpui::prelude::*;
use gpui::{Div, SharedString, Stateful, StatefulInteractiveElement, div, px};

use crate::theme::{color, solid};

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

pub fn percent(value: f64) -> String {
    format!("{:.1}%", format!("{:.1}", value).replace('.', ","))
}

pub fn duration_ms(value: i64) -> String {
    if value <= 0 {
        "—".to_string()
    } else if value < 1000 {
        format!("{} ms", number(value))
    } else if value < 60_000 {
        format!("{:.1} s", (value as f64 / 100.0).round() / 10.0)
    } else {
        format!("{} min", value / 60_000)
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Tone {
    Ready,
    Busy,
    Waiting,
    Muted,
    Error,
    Api,
    Accent,
    Dim,
}

impl Tone {
    pub fn color(self) -> gpui::Rgba {
        match self {
            Tone::Ready => solid(color::READY),
            Tone::Busy => solid(color::ACCENT),
            Tone::Waiting => solid(color::HEAT_3),
            Tone::Muted => solid(color::MUTED),
            Tone::Error => solid(color::ERROR),
            Tone::Api => solid(color::HEAT_2),
            Tone::Accent => solid(color::ACCENT),
            Tone::Dim => solid(color::HEAT_1),
        }
    }
}

/// Etiqueta com ponto de estado e texto (a cor nunca substitui o rótulo).
pub fn badge(label: impl Into<SharedString>, tone: Tone) -> Div {
    div()
        .flex()
        .items_center()
        .gap(px(6.))
        .px(px(8.))
        .py(px(3.))
        .rounded(px(4.))
        .bg(gpui::Rgba {
            a: 0.14,
            ..tone.color()
        })
        .text_xs()
        .text_color(tone.color())
        .child(div().size(px(6.)).rounded(px(3.)).bg(tone.color()))
        .child(label.into())
}

/// Painel com título e apoio opcional, como no design system.
pub fn panel(title: impl Into<SharedString>, subtitle: Option<SharedString>, content: Div) -> Div {
    let mut head = div().flex().items_center().justify_between().gap(px(12.));
    let title = title.into();
    let titles = div().flex().flex_col().gap(px(2.)).child(
        div()
            .text_lg()
            .font_weight(gpui::FontWeight::SEMIBOLD)
            .text_color(solid(color::INK))
            .child(title),
    );
    if let Some(subtitle) = subtitle {
        head = head.child(
            titles.child(
                div()
                    .text_sm()
                    .text_color(solid(color::MUTED))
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
        .rounded(px(13.))
        .border_1()
        .border_color(solid(color::LINE))
        .bg(solid(color::PANEL))
        .child(head)
        .child(content)
}

/// Cartão de métrica do painel.
pub fn metric(label: impl Into<SharedString>, value: impl Into<SharedString>) -> Div {
    div()
        .flex()
        .flex_col()
        .gap(px(5.))
        .min_w(px(120.))
        .child(
            div()
                .text_sm()
                .text_color(solid(color::MUTED))
                .child(label.into()),
        )
        .child(
            div()
                .text_2xl()
                .font_weight(gpui::FontWeight::MEDIUM)
                .text_color(solid(color::INK))
                .child(value.into()),
        )
}

/// Botão primário ou secundário do design system.
pub fn button(
    label: impl Into<SharedString>,
    primary: bool,
    on_click: impl Fn(&gpui::ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static,
) -> Stateful<Div> {
    let background = if primary {
        solid(color::ACCENT)
    } else {
        solid(color::CONTROL)
    };
    let ink = if primary {
        solid(color::ACCENT_INK)
    } else {
        solid(color::INK)
    };
    div()
        .flex()
        .items_center()
        .gap(px(6.))
        .px(px(13.))
        .py(px(8.))
        .rounded(px(8.))
        .border_1()
        .border_color(if primary {
            solid(color::ACCENT)
        } else {
            solid(color::LINE)
        })
        .bg(background)
        .text_sm()
        .font_weight(gpui::FontWeight::SEMIBOLD)
        .text_color(ink)
        .cursor_pointer()
        .id("action")
        .on_click(on_click)
        .child(label.into())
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
                .text_xs()
                .text_color(solid(color::MUTED))
                .child(column.to_string()),
        );
    }
    row
}

pub fn cell(text: impl Into<SharedString>) -> Div {
    div()
        .text_sm()
        .text_color(solid(color::INK))
        .child(text.into())
}
