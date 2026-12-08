use gpui::prelude::*;
use gpui::{Context, Div, StatefulInteractiveElement, div, px};

use crate::app::Playground;
use crate::theme::palette;
use crate::ui::widgets::{Tone, badge, panel};

/// Rótulo e tom do status de um servidor MCP.
pub fn mcp_status(status: &str) -> (&'static str, Tone) {
    match status {
        "connected" => ("Conectado", Tone::Ready),
        "disconnected" => ("Desconectado", Tone::Waiting),
        "error" => ("Erro", Tone::Error),
        _ => ("Desconhecido", Tone::Muted),
    }
}

/// Rótulo do transporte de um servidor MCP.
pub fn mcp_transport(transport: &str) -> String {
    match transport {
        "stdio" => "stdio".to_string(),
        "http" => "http".to_string(),
        "sse" => "sse".to_string(),
        other => other.to_string(),
    }
}

/// Texto curto para descrições longas.
pub fn short(text: &str, max_chars: usize) -> String {
    let trimmed = text.trim();
    if trimmed.chars().count() <= max_chars {
        return trimmed.to_string();
    }
    let mut out: String = trimmed.chars().take(max_chars.saturating_sub(1)).collect();
    out.push('…');
    out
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

/// Anel de foco visível para os itens acionáveis da seção.
fn focused(style: gpui::StyleRefinement) -> gpui::StyleRefinement {
    let p = palette();
    style
        .border_color(p.state_business_primary)
        .bg(p.interactive_bg_hover)
}

/// Seção Harness: skills, servidores MCP e catálogo de tools.
pub fn render(app: &Playground, cx: &mut Context<Playground>) -> Div {
    div()
        .flex()
        .flex_col()
        .gap(px(14.))
        .child(skills_panel(app, cx))
        .child(servers_panel(app, cx))
        .child(tools_panel(app, cx))
}

fn skills_panel(app: &Playground, cx: &mut Context<Playground>) -> Div {
    let content = match (&app.harness_skills, &app.harness_skills_error) {
        (_, Some(error)) => {
            error_state(&format!("Não foi possível consultar as skills: {}", error))
        }
        (None, None) => loading("Carregando skills…"),
        (Some(skills), None) if skills.is_empty() => div()
            .flex()
            .flex_col()
            .items_start()
            .gap(px(10.))
            .child(empty_state(
                "Nenhuma skill instalada ainda. Crie uma nova ou importe uma pasta com SKILL.md.",
            ))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(crate::ui::widgets::button(
                        "+ Instalar skill",
                        true,
                        cx.listener(|app, _event, window, cx| {
                            app.skill_form_open = true;
                            app.skill_form_error = None;
                            app.skill_name_focus.focus(window);
                            cx.notify();
                        }),
                    ))
                    .child(crate::ui::widgets::button(
                        "Importar pasta…",
                        false,
                        cx.listener(|app, _event, _window, cx| {
                            app.import_skill_folder(cx);
                        }),
                    )),
            ),
        (Some(skills), None) => {
            div()
                .flex()
                .flex_col()
                .gap(px(8.))
                .children(skills.iter().enumerate().map(|(index, skill)| {
                    let key = format!("skill:{}", skill.name);
                    let expanded = app.harness_expanded.contains(&key);
                    let toggle_key = key.clone();
                    let toggle_key_click = toggle_key.clone();
                    let p = palette();
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(6.))
                        .px(px(12.))
                        .py(px(10.))
                        .rounded(px(8.))
                        .border_1()
                        .border_color(p.border_l2)
                        .bg(p.bg_layer_2)
                        .cursor_pointer()
                        .id(("harness-skill", index))
                        .tab_index(0)
                        .focus(focused)
                        .hover(|style| style.bg(palette().interactive_bg_hover))
                        .on_click(cx.listener(move |app, _event, _window, cx| {
                            app.toggle_harness_item(toggle_key_click.clone(), cx);
                        }))
                        .on_key_down(cx.listener(
                            move |app, event: &gpui::KeyDownEvent, _window, cx| {
                                if matches!(
                                    event.keystroke.key.as_str(),
                                    "enter" | "return" | "space"
                                ) {
                                    app.toggle_harness_item(toggle_key.clone(), cx);
                                }
                            },
                        ))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .justify_between()
                                .gap(px(12.))
                                .child(
                                    div()
                                        .flex()
                                        .flex_col()
                                        .gap(px(2.))
                                        .child(
                                            div()
                                                .text_sm()
                                                .font_weight(gpui::FontWeight::MEDIUM)
                                                .text_color(p.label_primary)
                                                .child(skill.name.clone()),
                                        )
                                        .child(
                                            div()
                                                .text_xs()
                                                .text_color(p.label_caption)
                                                .child(short(&skill.description, 120)),
                                        ),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(8.))
                                        .child(badge(
                                            if skill.source.is_empty() {
                                                "Origem desconhecida".to_string()
                                            } else {
                                                skill.source.clone()
                                            },
                                            Tone::Muted,
                                        ))
                                        .child(badge(
                                            if skill.enabled {
                                                "Habilitada"
                                            } else {
                                                "Desabilitada"
                                            },
                                            if skill.enabled {
                                                Tone::Ready
                                            } else {
                                                Tone::Muted
                                            },
                                        )),
                                ),
                        )
                        .when(expanded, |this| {
                            this.child(div().text_xs().text_color(palette().label_caption).child(
                                if skill.path.is_empty() {
                                    "Caminho não informado.".to_string()
                                } else {
                                    skill.path.clone()
                                },
                            ))
                        })
                }))
        }
    };

    panel(
        "Skills",
        Some(
            app.harness_skills
                .as_ref()
                .map(|skills| format!("{} disponíveis", skills.len()).into())
                .unwrap_or_else(|| "Capacidades do agente".into()),
        ),
        content,
    )
}

fn servers_panel(app: &Playground, cx: &mut Context<Playground>) -> Div {
    let content = match (&app.harness_servers, &app.harness_servers_error) {
        (_, Some(error)) => error_state(&format!(
            "Não foi possível consultar os servidores MCP: {}",
            error
        )),
        (None, None) => loading("Carregando servidores MCP…"),
        (Some(servers), None) if servers.is_empty() => {
            empty_state("Nenhum servidor MCP registrado.")
        }
        (Some(servers), None) => {
            div()
                .flex()
                .flex_col()
                .gap(px(8.))
                .children(servers.iter().enumerate().map(|(index, server)| {
                    let key = format!("mcp:{}", server.name);
                    let expanded = app.harness_expanded.contains(&key);
                    let toggle_key = key.clone();
                    let toggle_key_click = toggle_key.clone();
                    let (status_label, status_tone) = mcp_status(&server.status);
                    let endpoint = if !server.url.is_empty() {
                        server.url.clone()
                    } else {
                        server.command.clone()
                    };
                    let p = palette();
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(6.))
                        .px(px(12.))
                        .py(px(10.))
                        .rounded(px(8.))
                        .border_1()
                        .border_color(p.border_l2)
                        .bg(p.bg_layer_2)
                        .cursor_pointer()
                        .id(("harness-mcp", index))
                        .tab_index(0)
                        .focus(focused)
                        .hover(|style| style.bg(palette().interactive_bg_hover))
                        .on_click(cx.listener(move |app, _event, _window, cx| {
                            app.toggle_harness_item(toggle_key_click.clone(), cx);
                        }))
                        .on_key_down(cx.listener(
                            move |app, event: &gpui::KeyDownEvent, _window, cx| {
                                if matches!(
                                    event.keystroke.key.as_str(),
                                    "enter" | "return" | "space"
                                ) {
                                    app.toggle_harness_item(toggle_key.clone(), cx);
                                }
                            },
                        ))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .justify_between()
                                .gap(px(12.))
                                .child(
                                    div()
                                        .flex()
                                        .flex_col()
                                        .gap(px(2.))
                                        .child(
                                            div()
                                                .text_sm()
                                                .font_weight(gpui::FontWeight::MEDIUM)
                                                .text_color(p.label_primary)
                                                .child(server.name.clone()),
                                        )
                                        .child(div().text_xs().text_color(p.label_caption).child(
                                            if endpoint.is_empty() {
                                                "Endpoint não informado".to_string()
                                            } else {
                                                endpoint
                                            },
                                        )),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(8.))
                                        .child(badge(mcp_transport(&server.transport), Tone::Api))
                                        .child(badge(status_label, status_tone)),
                                ),
                        )
                        .when(expanded, |this| {
                            this.child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap(px(4.))
                                    .text_xs()
                                    .text_color(palette().label_caption)
                                    .child(if server.tools.is_empty() {
                                        "Nenhuma tool exposta.".to_string()
                                    } else {
                                        format!("Tools: {}", server.tools.join(", "))
                                    }),
                            )
                        })
                }))
        }
    };

    panel(
        "Servidores MCP",
        Some(
            app.harness_servers
                .as_ref()
                .map(|servers| format!("{} registrados", servers.len()).into())
                .unwrap_or_else(|| "Transporte e status".into()),
        ),
        content,
    )
}

fn tools_panel(app: &Playground, cx: &mut Context<Playground>) -> Div {
    let content = match (&app.harness_tools, &app.harness_tools_error) {
        (_, Some(error)) => error_state(&format!(
            "Não foi possível consultar o catálogo de tools: {}",
            error
        )),
        (None, None) => loading("Carregando catálogo de tools…"),
        (Some(tools), None) if tools.is_empty() => empty_state("Nenhuma tool disponível."),
        (Some(tools), None) => {
            div()
                .flex()
                .flex_col()
                .gap(px(8.))
                .children(tools.iter().enumerate().map(|(index, tool)| {
                    let key = format!("tool:{}", tool.name);
                    let expanded = app.harness_expanded.contains(&key);
                    let toggle_key = key.clone();
                    let toggle_key_click = toggle_key.clone();
                    let p = palette();
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(6.))
                        .px(px(12.))
                        .py(px(10.))
                        .rounded(px(8.))
                        .border_1()
                        .border_color(p.border_l2)
                        .bg(p.bg_layer_2)
                        .cursor_pointer()
                        .id(("harness-tool", index))
                        .tab_index(0)
                        .focus(focused)
                        .hover(|style| style.bg(palette().interactive_bg_hover))
                        .on_click(cx.listener(move |app, _event, _window, cx| {
                            app.toggle_harness_item(toggle_key_click.clone(), cx);
                        }))
                        .on_key_down(cx.listener(
                            move |app, event: &gpui::KeyDownEvent, _window, cx| {
                                if matches!(
                                    event.keystroke.key.as_str(),
                                    "enter" | "return" | "space"
                                ) {
                                    app.toggle_harness_item(toggle_key.clone(), cx);
                                }
                            },
                        ))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .justify_between()
                                .gap(px(12.))
                                .child(
                                    div()
                                        .flex()
                                        .flex_col()
                                        .gap(px(2.))
                                        .child(
                                            div()
                                                .text_sm()
                                                .font_weight(gpui::FontWeight::MEDIUM)
                                                .text_color(p.label_primary)
                                                .child(tool.name.clone()),
                                        )
                                        .child(
                                            div()
                                                .text_xs()
                                                .text_color(p.label_caption)
                                                .child(short(&tool.description, 120)),
                                        ),
                                )
                                .child(badge(
                                    if tool.source.is_empty() {
                                        "Origem desconhecida".to_string()
                                    } else {
                                        tool.source.clone()
                                    },
                                    Tone::Muted,
                                )),
                        )
                        .when(expanded, |this| {
                            this.child(div().text_xs().text_color(palette().label_caption).child(
                                if tool.description.trim().is_empty() {
                                    "Sem descrição publicada.".to_string()
                                } else {
                                    tool.description.clone()
                                },
                            ))
                        })
                }))
        }
    };

    panel(
        "Catálogo de tools",
        Some(
            app.harness_tools
                .as_ref()
                .map(|tools| format!("{} tools", tools.len()).into())
                .unwrap_or_else(|| "Tools expostas pelo harness".into()),
        ),
        content,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn status_labels_are_distinct() {
        assert_eq!(mcp_status("connected").0, "Conectado");
        assert_eq!(mcp_status("disconnected").0, "Desconectado");
        assert_eq!(mcp_status("error").0, "Erro");
        assert_eq!(mcp_status("unknown").0, "Desconhecido");
        assert_eq!(mcp_status("").0, "Desconhecido");
    }

    #[test]
    fn transport_labels_keep_the_contract_values() {
        assert_eq!(mcp_transport("stdio"), "stdio");
        assert_eq!(mcp_transport("http"), "http");
        assert_eq!(mcp_transport("sse"), "sse");
        assert_eq!(mcp_transport("outro"), "outro");
    }

    #[test]
    fn short_text_truncates_with_an_ellipsis() {
        assert_eq!(short("abc", 10), "abc");
        assert_eq!(short("abcdef", 4), "abc…");
    }
}
