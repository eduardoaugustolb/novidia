use gpui::prelude::*;
use gpui::{Context, Div, StatefulInteractiveElement, div, px};

use crate::app::{Playground, RightbarTab};
use crate::theme::palette;
use crate::ui::widgets::{Tone, badge, panel};

/// Rótulo do arquivo entregável, com reserva para caminhos vazios.
pub fn path_label(path: &str) -> String {
    let trimmed = path.trim();
    if trimmed.is_empty() {
        "Caminho não informado".to_string()
    } else {
        trimmed.to_string()
    }
}

/// Texto da descrição do entregável.
pub fn description_label(description: Option<&str>) -> String {
    match description.map(str::trim) {
        Some(description) if !description.is_empty() => description.to_string(),
        _ => "Sem descrição publicada.".to_string(),
    }
}

fn loading(message: &str) -> Div {
    div()
        .py(px(12.))
        .text_sm()
        .text_color(palette().label_caption)
        .child(message.to_string())
}

fn empty_state(message: &str) -> Div {
    let p = palette();
    div()
        .px(px(12.))
        .py(px(14.))
        .rounded(px(8.))
        .border_1()
        .border_color(p.border_l2)
        .text_sm()
        .text_color(p.label_caption)
        .child(message.to_string())
}

fn error_state(message: &str) -> Div {
    let p = palette();
    div()
        .flex()
        .flex_col()
        .gap(px(8.))
        .px(px(12.))
        .py(px(12.))
        .rounded(px(8.))
        .border_1()
        .border_color(p.border_l2)
        .bg(p.state_error_wash)
        .child(badge("Erro", Tone::Error))
        .child(
            div()
                .text_sm()
                .text_color(p.label_primary)
                .child(message.to_string()),
        )
}

/// Aviso de consulta falha sobre um retrato ainda válido.
fn stale_notice(error: &str) -> Div {
    let p = palette();
    div()
        .flex()
        .items_center()
        .gap(px(8.))
        .px(px(12.))
        .py(px(9.))
        .rounded(px(8.))
        .border_1()
        .border_color(p.border_l2)
        .bg(p.state_error_wash)
        .child(badge("Atualização falhou", Tone::Error))
        .child(
            div()
                .text_sm()
                .text_color(p.label_primary)
                .child(format!("Exibindo o último estado válido. {}", error)),
        )
}

/// Seção Entregáveis: arquivos entregues ao usuário.
pub fn render(app: &Playground, cx: &mut Context<Playground>) -> Div {
    let Some(deliverables) = &app.deliverables else {
        let content = match &app.deliverables_error {
            Some(error) => error_state(&format!(
                "Não foi possível consultar os entregáveis: {}",
                error
            )),
            None => loading("Carregando os entregáveis…"),
        };
        return panel(
            "Entregáveis",
            Some("Arquivos entregues ao usuário".into()),
            content,
        );
    };

    let notice = app.deliverables_error.as_deref().map(stale_notice);
    if deliverables.is_empty() {
        return div()
            .flex()
            .flex_col()
            .gap(px(14.))
            .when_some(notice, |this, notice| this.child(notice))
            .child(panel(
                "Entregáveis",
                Some("Arquivos entregues ao usuário".into()),
                empty_state("Nenhum arquivo entregue."),
            ));
    }

    div()
        .flex()
        .flex_col()
        .gap(px(14.))
        .when_some(notice, |this, notice| this.child(notice))
        .child(panel(
            "Entregáveis",
            Some(format!("{} arquivos entregues", deliverables.len()).into()),
            div()
                .flex()
                .flex_col()
                .gap(px(8.))
                .children(deliverables.iter().enumerate().map(|(index, deliverable)| {
                    let p = palette();
                    let path = deliverable.path.clone();
                    let can_open = !path.trim().is_empty();
                    div()
                        .id(("deliverable-item", index))
                        .flex()
                        .flex_col()
                        .gap(px(4.))
                        .px(px(12.))
                        .py(px(10.))
                        .rounded(px(8.))
                        .border_1()
                        .border_color(p.border_l2)
                        .bg(p.bg_layer_2)
                        .when(can_open, |this| {
                            this.cursor_pointer()
                                .hover(|style| style.bg(palette().interactive_bg_hover))
                                .on_click(cx.listener(move |app, _event, _window, cx| {
                                    app.rightbar_tab = RightbarTab::Files;
                                    app.open_workspace_file(path.clone(), cx);
                                }))
                        })
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .justify_between()
                                .gap(px(8.))
                                .child(
                                    div()
                                        .text_sm()
                                        .font_weight(gpui::FontWeight::MEDIUM)
                                        .text_color(p.label_primary)
                                        .child(path_label(&deliverable.path)),
                                )
                                .when(can_open, |this| {
                                    this.child(
                                        div()
                                            .text_xs()
                                            .text_color(p.state_business_primary)
                                            .child("Abrir →"),
                                    )
                                }),
                        )
                        .child(
                            div()
                                .text_xs()
                                .text_color(p.label_caption)
                                .child(description_label(deliverable.description.as_deref())),
                        )
                })),
        ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn path_labels_have_a_fallback() {
        assert_eq!(path_label("/tmp/relatorio.pdf"), "/tmp/relatorio.pdf");
        assert_eq!(path_label("  "), "Caminho não informado");
        assert_eq!(path_label(""), "Caminho não informado");
    }

    #[test]
    fn description_labels_have_a_fallback() {
        assert_eq!(description_label(Some("Resumo")), "Resumo");
        assert_eq!(description_label(None), "Sem descrição publicada.");
        assert_eq!(description_label(Some("   ")), "Sem descrição publicada.");
    }
}
