use gpui::prelude::*;
use gpui::{Animation, AnimationExt, Context, Div, SharedString, StatefulInteractiveElement, Window, div, px};

use crate::api::models::ScheduleRule;
use crate::app::Playground;
use crate::theme::{alpha_of, palette, radius};
use crate::ui::motion::{DURATION_NORMAL, ease_out_emil};
use crate::ui::widgets::{Tone, badge, button, button_small, panel, radio_dot};

/// Rótulo e tom do status de uma tarefa agendada.
pub fn status_label(status: &str) -> (&'static str, Tone) {
    match status {
        "active" => ("Ativa", Tone::Ready),
        "paused" => ("Pausada", Tone::Waiting),
        "ended" => ("Encerrada", Tone::Muted),
        _ => ("Desconhecido", Tone::Muted),
    }
}

/// Duração curta em português (segundos, minutos ou horas).
fn duration_words(seconds: i64) -> String {
    if seconds < 60 {
        format!("{} s", seconds)
    } else if seconds < 3_600 {
        format!("{} min", seconds / 60)
    } else {
        format!("{} h", seconds / 3_600)
    }
}

/// Detecta horários do dia no formato `HH:MM`.
fn is_time_only(value: &str) -> bool {
    let Some((hours, minutes)) = value.split_once(':') else {
        return false;
    };
    hours.len() == 2
        && minutes.len() == 2
        && hours.chars().all(|c| c.is_ascii_digit())
        && minutes.chars().all(|c| c.is_ascii_digit())
}

/// Converte um instante ISO em data e hora legíveis.
pub fn format_timestamp(iso: &str) -> String {
    let trimmed = iso.trim();
    let Some((date, time)) = trimmed.split_once('T') else {
        return trimmed.to_string();
    };
    let date_parts: Vec<&str> = date.split('-').collect();
    if date_parts.len() != 3 {
        return trimmed.to_string();
    }
    let clock: String = time.chars().take(5).collect();
    if clock.len() < 5 || !clock.contains(':') {
        return trimmed.to_string();
    }
    format!(
        "{}/{}/{} às {}",
        date_parts[2], date_parts[1], date_parts[0], clock
    )
}

/// Texto legível da regra de recorrência.
pub fn rule_label(rule: &ScheduleRule) -> String {
    match rule.kind.as_str() {
        "after" => match rule.after_seconds {
            Some(seconds) if seconds >= 0 => format!("daqui a {}", duration_words(seconds)),
            _ => "após um atraso".to_string(),
        },
        "every" => match rule.every_seconds {
            Some(seconds) if seconds > 0 => format!("a cada {}", duration_words(seconds)),
            _ => "repetidamente".to_string(),
        },
        "at" => match rule.at.as_deref().map(str::trim) {
            Some(at) if !at.is_empty() => {
                if is_time_only(at) {
                    format!("todo dia às {}", at)
                } else {
                    format!("em {}", format_timestamp(at))
                }
            }
            _ => "em um horário definido".to_string(),
        },
        "cron" => match rule.expression.as_deref().map(str::trim) {
            Some(expression) if !expression.is_empty() => format!("cron {}", expression),
            _ => "cron não informado".to_string(),
        },
        "" => "regra não informada".to_string(),
        other => format!("regra {}", other),
    }
}

/// Rótulo da sessão que criou a tarefa.
pub fn session_label(session_id: Option<&str>) -> String {
    match session_id.map(str::trim) {
        Some(session) if !session.is_empty() => format!("Sessão {}", session),
        _ => "Sessão desconhecida".to_string(),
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

/// Anel de foco visível para os itens acionáveis da seção.
fn focused(style: gpui::StyleRefinement) -> gpui::StyleRefinement {
    let p = palette();
    style
        .border_color(p.state_business_primary)
        .bg(p.interactive_bg_hover)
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

/// Seção Agenda: tarefas agendadas pelo harness com formulário de criação e ações.
pub fn render(app: &Playground, window: &Window, cx: &mut Context<Playground>) -> Div {
    let form_card = if app.schedule_form_open {
        Some(
            schedule_form(app, window, cx).with_animation(
                "schedule-form-enter",
                Animation::new(DURATION_NORMAL).with_easing(ease_out_emil),
                |el, delta| el.mt(px(8.0 * (1.0 - delta))).opacity(delta),
            ),
        )
    } else {
        None
    };

    let Some(schedules) = &app.schedules else {
        let content = match &app.schedules_error {
            Some(error) => error_state(&format!("Não foi possível consultar a agenda: {}", error)),
            None => loading("Carregando a agenda…"),
        };
        return div()
            .flex()
            .flex_col()
            .gap(px(14.))
            .when_some(form_card, |this, card| this.child(card))
            .child(panel(
                "Agenda",
                Some("Tarefas agendadas do harness".into()),
                content,
            ));
    };

    let notice = app.schedules_error.as_deref().map(stale_notice);
    if schedules.is_empty() {
        let empty = div()
            .flex()
            .flex_col()
            .items_start()
            .gap(px(10.))
            .child(empty_state("Nenhuma tarefa agendada ainda."))
            .when(!app.schedule_form_open, |this| {
                this.child(button(
                    "+ Agendar primeira tarefa",
                    true,
                    cx.listener(|app, _event, window, cx| {
                        app.schedule_form_open = true;
                        app.schedule_form_error = None;
                        app.schedule_prompt_focus.focus(window);
                        cx.notify();
                    }),
                ))
            });
        return div()
            .flex()
            .flex_col()
            .gap(px(14.))
            .when_some(form_card, |this, card| this.child(card))
            .when_some(notice, |this, notice| this.child(notice))
            .child(panel(
                "Agenda",
                Some("Tarefas agendadas do harness".into()),
                empty,
            ));
    }

    div()
        .flex()
        .flex_col()
        .gap(px(14.))
        .when_some(form_card, |this, card| this.child(card))
        .when_some(notice, |this, notice| this.child(notice))
        .child(panel(
            "Agenda",
            Some(format!("{} tarefas agendadas", schedules.len()).into()),
            div().flex().flex_col().gap(px(8.)).children(
                schedules
                    .iter()
                    .enumerate()
                    .map(|(index, schedule)| schedule_card(app, schedule, index, cx)),
            ),
        ))
}

fn schedule_form(app: &Playground, window: &Window, cx: &mut Context<Playground>) -> Div {
    let p = palette();
    let prompt_focused = app.schedule_prompt_focus.is_focused(window);
    let value_focused = app.schedule_rule_focus.is_focused(window);

    let prompt_input = div()
        .id("schedule-prompt-input")
        .w_full()
        .min_h(px(38.))
        .px(px(12.))
        .py(px(8.))
        .rounded(px(radius::MD))
        .bg(p.bg_layer_1)
        .border_1()
        .border_color(if prompt_focused {
            p.state_business_primary
        } else {
            p.border_l3
        })
        .text_sm()
        .text_color(if app.schedule_prompt_input.is_empty() {
            p.label_caption
        } else {
            p.label_primary
        })
        .cursor_text()
        .track_focus(&app.schedule_prompt_focus.clone())
        .on_click(cx.listener(|app, _event, window, _cx| {
            app.schedule_prompt_focus.focus(window);
        }))
        .on_key_down(cx.listener(|app, event: &gpui::KeyDownEvent, _window, cx| {
            match event.keystroke.key.as_str() {
                "backspace" => {
                    app.schedule_prompt_input.pop();
                    app.schedule_form_error = None;
                    cx.stop_propagation();
                    cx.notify();
                }
                "enter" | "return" => {
                    app.submit_schedule_form(cx);
                    cx.stop_propagation();
                }
                _ => {
                    if let Some(ch) = crate::ui::composer::key_to_char(event) {
                        app.schedule_prompt_input.push(ch);
                        app.schedule_form_error = None;
                        cx.stop_propagation();
                        cx.notify();
                    }
                }
            }
        }))
        .child(if app.schedule_prompt_input.is_empty() {
            "O que o agente deve fazer? (ex.: Rodar testes e resumir falhas)".to_string()
        } else {
            app.schedule_prompt_input.clone()
        });

    let rules = [
        ("every", "A cada N min", "30"),
        ("after", "Daqui a N min", "15"),
        ("at", "Horário (HH:MM)", "09:00"),
        ("cron", "Cron", "0 9 * * *"),
    ];
    let rule_choices = div().flex().flex_wrap().gap(px(6.)).children(rules.into_iter().map(
        |(kind, label, default_val)| {
            let selected = app.schedule_rule_kind == kind;
            div()
                .id(SharedString::from(format!("schedule-rule-{}", kind)))
                .cursor_pointer()
                .flex()
                .items_center()
                .gap(px(8.))
                .px(px(10.))
                .py(px(7.))
                .rounded(px(radius::MD))
                .bg(if selected {
                    alpha_of(p.state_business_primary, 0.12)
                } else {
                    p.bg_layer_1
                })
                .border_1()
                .border_color(if selected {
                    p.state_business_primary
                } else {
                    p.border_l2
                })
                .hover(|style| style.bg(palette().interactive_bg_hover))
                .on_click(cx.listener(move |app, _event, _window, cx| {
                    app.schedule_rule_kind = kind.to_string();
                    app.schedule_rule_value = default_val.to_string();
                    app.schedule_form_error = None;
                    cx.notify();
                }))
                .child(radio_dot(selected))
                .child(
                    div()
                        .text_xs()
                        .font_weight(gpui::FontWeight::MEDIUM)
                        .text_color(p.label_primary)
                        .child(label),
                )
        },
    ));

    let value_placeholder = match app.schedule_rule_kind.as_str() {
        "every" => "Intervalo em minutos (ex.: 30)",
        "after" => "Atraso em minutos (ex.: 15)",
        "at" => "Horário HH:MM ou RFC3339 (ex.: 09:00)",
        _ => "Expressão cron (ex.: 0 9 * * *)",
    };
    let value_input = div()
        .id("schedule-value-input")
        .flex_1()
        .min_w(px(180.))
        .h(px(36.))
        .px(px(12.))
        .flex()
        .items_center()
        .rounded(px(radius::MD))
        .bg(p.bg_layer_1)
        .border_1()
        .border_color(if value_focused {
            p.state_business_primary
        } else {
            p.border_l3
        })
        .text_sm()
        .text_color(if app.schedule_rule_value.is_empty() {
            p.label_caption
        } else {
            p.label_primary
        })
        .cursor_text()
        .track_focus(&app.schedule_rule_focus.clone())
        .on_click(cx.listener(|app, _event, window, _cx| {
            app.schedule_rule_focus.focus(window);
        }))
        .on_key_down(cx.listener(|app, event: &gpui::KeyDownEvent, _window, cx| {
            match event.keystroke.key.as_str() {
                "backspace" => {
                    app.schedule_rule_value.pop();
                    app.schedule_form_error = None;
                    cx.stop_propagation();
                    cx.notify();
                }
                "enter" | "return" => {
                    app.submit_schedule_form(cx);
                    cx.stop_propagation();
                }
                _ => {
                    if let Some(ch) = crate::ui::composer::key_to_char(event) {
                        app.schedule_rule_value.push(ch);
                        app.schedule_form_error = None;
                        cx.stop_propagation();
                        cx.notify();
                    }
                }
            }
        }))
        .child(if app.schedule_rule_value.is_empty() {
            value_placeholder.to_string()
        } else {
            app.schedule_rule_value.clone()
        });

    panel(
        "Nova tarefa agendada",
        Some("O agente executará a instrução automaticamente na frequência escolhida".into()),
        div()
            .flex()
            .flex_col()
            .gap(px(10.))
            .child(prompt_input)
            .child(rule_choices)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(value_input)
                    .child(button(
                        "Agendar",
                        true,
                        cx.listener(|app, _event, _window, cx| {
                            app.submit_schedule_form(cx);
                        }),
                    ))
                    .child(button(
                        "Cancelar",
                        false,
                        cx.listener(|app, _event, _window, cx| {
                            app.schedule_form_open = false;
                            app.schedule_form_error = None;
                            cx.notify();
                        }),
                    )),
            )
            .when_some(app.schedule_form_error.clone(), |el, err| {
                el.child(
                    div()
                        .px(px(10.))
                        .py(px(6.))
                        .rounded(px(radius::SM))
                        .bg(alpha_of(p.state_error, 0.14))
                        .text_xs()
                        .text_color(p.state_error)
                        .child(err),
                )
            }),
    )
}

fn schedule_card(
    app: &Playground,
    schedule: &crate::api::models::Schedule,
    index: usize,
    cx: &mut Context<Playground>,
) -> gpui::Stateful<Div> {
    let key = format!("schedule:{}", schedule.id);
    let expanded = app.schedule_expanded.contains(&key);
    let toggle_key = key.clone();
    let toggle_key_click = key.clone();
    let (status_text, status_tone) = status_label(&schedule.status);
    let title = if schedule.title.trim().is_empty() {
        "Tarefa sem título".to_string()
    } else {
        schedule.title.clone()
    };
    let occurrence = match schedule.scheduled_at.as_deref() {
        Some(at) if !at.trim().is_empty() => format_timestamp(at),
        _ => "—".to_string(),
    };

    let p = palette();

    let id_run = schedule.id.clone();
    let id_toggle = schedule.id.clone();
    let id_cancel = schedule.id.clone();
    let is_paused = schedule.status == "paused";
    let is_ended = schedule.status == "ended";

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
        .id(("schedule-item", index))
        .tab_index(0)
        .focus(focused)
        .hover(|style| style.bg(palette().interactive_bg_hover))
        .on_click(cx.listener(move |app, _event, _window, cx| {
            app.toggle_schedule_item(toggle_key_click.clone(), cx);
        }))
        .on_key_down(
            cx.listener(move |app, event: &gpui::KeyDownEvent, _window, cx| {
                if matches!(event.keystroke.key.as_str(), "enter" | "return" | "space") {
                    app.toggle_schedule_item(toggle_key.clone(), cx);
                }
            }),
        )
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap(px(12.))
                .child(
                    div()
                        .flex_1()
                        .text_sm()
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_color(p.label_primary)
                        .child(title),
                )
                .child(badge(status_text, status_tone)),
        )
        .child(div().text_xs().text_color(p.label_caption).child(
            if schedule.prompt.trim().is_empty() {
                "Sem prompt publicado.".to_string()
            } else {
                short(&schedule.prompt, 140)
            },
        ))
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .justify_between()
                .gap(px(8.))
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap(px(8.))
                        .child(badge(
                            format!("Próxima ocorrência: {}", occurrence),
                            Tone::Api,
                        ))
                        .child(badge(rule_label(&schedule.rule), Tone::Muted))
                        .child(badge(
                            session_label(schedule.session_id.as_deref()),
                            Tone::Dim,
                        )),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .on_mouse_down(gpui::MouseButton::Left, |_event, _window, cx| {
                            cx.stop_propagation();
                        })
                        .when(!is_ended, |this| {
                            this.child(button_small(
                                "Executar agora",
                                true,
                                cx.listener(move |app, _event, _window, cx| {
                                    app.run_schedule_now(id_run.clone(), cx);
                                }),
                            ))
                            .child(button_small(
                                if is_paused { "Retomar" } else { "Pausar" },
                                false,
                                cx.listener(move |app, _event, _window, cx| {
                                    app.toggle_schedule_pause(id_toggle.clone(), !is_paused, cx);
                                }),
                            ))
                        })
                        .child(button_small(
                            "Remover",
                            false,
                            cx.listener(move |app, _event, _window, cx| {
                                app.cancel_schedule(id_cancel.clone(), cx);
                            }),
                        )),
                ),
        )
        .when(expanded, |this| {
            this.child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .pl(px(16.))
                    .text_xs()
                    .text_color(palette().label_caption)
                    .child(if schedule.prompt.trim().is_empty() {
                        "Sem prompt publicado.".to_string()
                    } else {
                        schedule.prompt.clone()
                    })
                    .child(format!(
                        "Criada em {}",
                        match schedule.created_at.as_deref() {
                            Some(at) if !at.trim().is_empty() => format_timestamp(at),
                            _ => "—".to_string(),
                        }
                    )),
            )
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::models::ScheduleRule;

    fn rule(kind: &str) -> ScheduleRule {
        ScheduleRule {
            kind: kind.to_string(),
            ..Default::default()
        }
    }

    #[test]
    fn status_labels_cover_the_schedule_contract() {
        assert_eq!(status_label("active").0, "Ativa");
        assert_eq!(status_label("paused").0, "Pausada");
        assert_eq!(status_label("ended").0, "Encerrada");
        assert_eq!(status_label("outro").0, "Desconhecido");
        assert_eq!(status_label("").0, "Desconhecido");
    }

    #[test]
    fn status_tones_are_distinct_for_each_state() {
        assert_eq!(status_label("active").1, Tone::Ready);
        assert_eq!(status_label("paused").1, Tone::Waiting);
        assert_eq!(status_label("ended").1, Tone::Muted);
    }

    #[test]
    fn rule_labels_are_readable() {
        let after = ScheduleRule {
            kind: "after".into(),
            after_seconds: Some(10),
            ..Default::default()
        };
        assert_eq!(rule_label(&after), "daqui a 10 s");

        let at = ScheduleRule {
            kind: "at".into(),
            at: Some("03:00".into()),
            ..Default::default()
        };
        assert_eq!(rule_label(&at), "todo dia às 03:00");

        let cron = ScheduleRule {
            kind: "cron".into(),
            expression: Some("0 9 * * 1-5".into()),
            ..Default::default()
        };
        assert_eq!(rule_label(&cron), "cron 0 9 * * 1-5");

        let every = ScheduleRule {
            kind: "every".into(),
            every_seconds: Some(300),
            ..Default::default()
        };
        assert_eq!(rule_label(&every), "a cada 5 min");
    }

    #[test]
    fn rule_labels_fall_back_when_the_contract_is_partial() {
        assert_eq!(rule_label(&rule("")), "regra não informada");
        assert_eq!(rule_label(&rule("after")), "após um atraso");
        assert_eq!(rule_label(&rule("every")), "repetidamente");
        assert_eq!(rule_label(&rule("at")), "em um horário definido");
        assert_eq!(rule_label(&rule("cron")), "cron não informado");
        assert_eq!(rule_label(&rule("outro")), "regra outro");
    }

    #[test]
    fn timestamps_are_formatted_for_reading() {
        assert_eq!(
            format_timestamp("2026-12-04T12:00:00Z"),
            "04/12/2026 às 12:00"
        );
        assert_eq!(format_timestamp("2026-12-04"), "2026-12-04");
        assert_eq!(format_timestamp(""), "");
    }

    #[test]
    fn session_labels_have_a_fallback() {
        assert_eq!(session_label(Some("s1")), "Sessão s1");
        assert_eq!(session_label(None), "Sessão desconhecida");
        assert_eq!(session_label(Some("  ")), "Sessão desconhecida");
    }

    #[test]
    fn short_text_truncates_with_an_ellipsis() {
        assert_eq!(short("abc", 10), "abc");
        assert_eq!(short("abcdef", 4), "abc…");
    }
}
