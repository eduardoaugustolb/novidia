use gpui::prelude::*;
use gpui::{Context, Div, StatefulInteractiveElement, div, px};

use crate::api::models::ScheduleRule;
use crate::app::Playground;
use crate::theme::palette;
use crate::ui::widgets::{Tone, badge, panel};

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

/// Seção Agenda: tarefas agendadas pelo harness.
pub fn render(app: &Playground, cx: &mut Context<Playground>) -> Div {
    let Some(schedules) = &app.schedules else {
        let content = match &app.schedules_error {
            Some(error) => error_state(&format!("Não foi possível consultar a agenda: {}", error)),
            None => loading("Carregando a agenda…"),
        };
        return panel(
            "Agenda",
            Some("Tarefas agendadas do harness".into()),
            content,
        );
    };

    let notice = app.schedules_error.as_deref().map(stale_notice);
    if schedules.is_empty() {
        return div()
            .flex()
            .flex_col()
            .gap(px(14.))
            .when_some(notice, |this, notice| this.child(notice))
            .child(panel(
                "Agenda",
                Some("Tarefas agendadas do harness".into()),
                empty_state("Nenhuma tarefa agendada."),
            ));
    }

    div()
        .flex()
        .flex_col()
        .gap(px(14.))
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
