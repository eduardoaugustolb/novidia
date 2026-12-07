use gpui::prelude::*;
use gpui::{Context, Div, StatefulInteractiveElement, div, px};

use crate::api::models::{PlannerGoal, PlannerState, PlannerStep, PlannerTodo};
use crate::app::Playground;
use crate::theme::palette;
use crate::ui::widgets::{Tone, badge, panel};

/// Rótulo e tom do status de uma tarefa ou passo.
pub fn status_label(status: &str) -> (&'static str, Tone) {
    match status {
        "pending" => ("Pendente", Tone::Dim),
        "in_progress" => ("Em andamento", Tone::Accent),
        "blocked" => ("Bloqueado", Tone::Error),
        "done" | "completed" => ("Concluído", Tone::Ready),
        "cancelled" | "canceled" => ("Cancelado", Tone::Muted),
        _ => ("Desconhecido", Tone::Muted),
    }
}

/// Rótulo e tom da prioridade de uma tarefa.
pub fn priority_label(priority: &str) -> (&'static str, Tone) {
    match priority {
        "low" => ("Baixa", Tone::Muted),
        "normal" => ("Normal", Tone::Api),
        "high" => ("Alta", Tone::Accent),
        "critical" => ("Crítica", Tone::Error),
        _ => ("Sem prioridade", Tone::Muted),
    }
}

/// Converte o progresso do planner em porcentagem.
///
/// O planner publica a fração concluída (`0` a `1`); valores acima de `1`
/// são tratados como porcentagem direta para tolerar o outro formato.
pub fn progress_pct(value: f64) -> f64 {
    if !value.is_finite() {
        return 0.0;
    }
    let pct = if value <= 1.0 { value * 100.0 } else { value };
    pct.clamp(0.0, 100.0)
}

/// Formata um número sem casas decimais quando é inteiro.
pub fn format_number(value: f64) -> String {
    if !value.is_finite() {
        return "—".to_string();
    }
    if (value - value.trunc()).abs() < f64::EPSILON {
        format!("{}", value.trunc() as i64)
    } else {
        format!("{:.1}", value).replace('.', ",")
    }
}

/// Índice do passo em execução (ou do primeiro passo ainda pendente).
pub fn current_step_index(steps: &[PlannerStep]) -> Option<usize> {
    if let Some(index) = steps.iter().position(|step| step.status == "in_progress") {
        return Some(index);
    }
    steps
        .iter()
        .position(|step| step.status == "pending" || step.status.is_empty())
}

/// Objetivo marcado como atual pelo planner.
pub fn current_goal(state: &PlannerState) -> Option<&PlannerGoal> {
    let id = state.current_goal_id.as_deref()?;
    state.goals.iter().find(|goal| goal.id == id)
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

/// Aviso de consulta falha sobre um snapshot ainda válido.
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

/// Barra de progresso em células discretas (sem widget nativo).
fn progress_bar(pct: f64) -> Div {
    const CELLS: usize = 10;
    let filled = (pct / 100.0 * CELLS as f64).floor() as usize;
    let partial = (pct / 100.0 * CELLS as f64) - filled as f64;
    let p = palette();
    div()
        .flex()
        .items_center()
        .gap(px(3.))
        .children((0..CELLS).map(|index| {
            let background = if index < filled {
                p.state_business_primary
            } else if index == filled && partial > 0.01 {
                p.label_tertiary
            } else {
                p.bg_layer_3
            };
            div().size(px(8.)).rounded(px(3.)).bg(background)
        }))
}

/// Métricas de um objetivo: valor atual sobre o alvo.
fn metrics_list(goal: &PlannerGoal) -> Div {
    if goal.metrics.is_empty() {
        return div();
    }
    div()
        .flex()
        .flex_col()
        .gap(px(6.))
        .children(goal.metrics.iter().map(|metric| {
            let p = palette();
            let unit = metric.unit.clone().unwrap_or_default();
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap(px(12.))
                .px(px(10.))
                .py(px(7.))
                .rounded(px(7.))
                .bg(p.bg_base)
                .child(
                    div()
                        .text_sm()
                        .text_color(p.label_caption)
                        .child(metric.name.clone()),
                )
                .child(
                    div()
                        .text_sm()
                        .font_weight(gpui::FontWeight::MEDIUM)
                        .text_color(p.label_primary)
                        .child(format!(
                            "{} / {}{}",
                            format_number(metric.current),
                            format_number(metric.target),
                            if unit.is_empty() {
                                String::new()
                            } else {
                                format!(" {}", unit)
                            }
                        )),
                )
        }))
}

/// Seção Plano: objetivos, plano e tarefas do planner.
pub fn render(app: &Playground, cx: &mut Context<Playground>) -> Div {
    let Some(state) = &app.plan_state else {
        let content = match &app.plan_error {
            Some(error) => error_state(&format!("Não foi possível consultar o planner: {}", error)),
            None => loading("Carregando o plano…"),
        };
        return panel(
            "Plano",
            Some("Estado do planner do harness".into()),
            content,
        );
    };

    let is_empty = state.goals.is_empty() && state.plan.steps.is_empty() && state.todos.is_empty();
    if is_empty {
        return panel(
            "Plano",
            Some("Estado do planner do harness".into()),
            empty_state("O planner ainda não definiu objetivos, plano ou tarefas."),
        );
    }

    let notice = app.plan_error.as_deref().map(stale_notice);
    div()
        .flex()
        .flex_col()
        .gap(px(14.))
        .when_some(notice, |this, notice| this.child(notice))
        .child(current_goal_panel(state))
        .child(other_goals_panel(app, state, cx))
        .child(plan_panel(app, state, cx))
        .child(tasks_panel(app, state, cx))
}

fn current_goal_panel(state: &PlannerState) -> Div {
    let content = match current_goal(state) {
        Some(goal) => {
            let p = palette();
            let (status_text, status_tone) = status_label(&goal.status);
            let pct = progress_pct(goal.progress);
            div()
                .flex()
                .flex_col()
                .gap(px(10.))
                .px(px(12.))
                .py(px(12.))
                .rounded(px(8.))
                .border_1()
                .border_color(p.state_business_primary)
                .bg(p.bg_layer_2)
                .child(
                    div()
                        .text_lg()
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_color(p.label_primary)
                        .child(goal.objective.clone()),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .child(badge(status_text, status_tone))
                        .child(badge(
                            format!("{}% concluído", format_number(pct)),
                            Tone::Muted,
                        )),
                )
                .child(progress_bar(pct))
                .child(metrics_list(goal))
        }
        None => empty_state("Nenhum objetivo ativo no planner."),
    };

    panel(
        "Objetivo atual",
        Some(
            state
                .current_goal_id
                .clone()
                .unwrap_or_else(|| "Nenhum objetivo ativo".to_string())
                .into(),
        ),
        content,
    )
}

fn other_goals_panel(app: &Playground, state: &PlannerState, cx: &mut Context<Playground>) -> Div {
    let current_id = state.current_goal_id.clone();
    let others: Vec<&PlannerGoal> = state
        .goals
        .iter()
        .filter(|goal| Some(goal.id.as_str()) != current_id.as_deref())
        .collect();

    let content = if others.is_empty() {
        empty_state("Nenhum outro objetivo publicado.")
    } else {
        div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .children(others.into_iter().enumerate().map(|(index, goal)| {
                let key = format!("goal:{}", goal.id);
                let expanded = app.plan_expanded.contains(&key);
                let toggle_key = key.clone();
                let toggle_key_click = toggle_key.clone();
                let (status_text, status_tone) = status_label(&goal.status);
                let pct = progress_pct(goal.progress);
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
                    .id(("plan-goal", index))
                    .tab_index(0)
                    .focus(focused)
                    .hover(|style| style.bg(palette().interactive_bg_hover))
                    .on_click(cx.listener(move |app, _event, _window, cx| {
                        app.toggle_plan_item(toggle_key_click.clone(), cx);
                    }))
                    .on_key_down(cx.listener(
                        move |app, event: &gpui::KeyDownEvent, _window, cx| {
                            if matches!(event.keystroke.key.as_str(), "enter" | "return" | "space")
                            {
                                app.toggle_plan_item(toggle_key.clone(), cx);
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
                                    .text_sm()
                                    .font_weight(gpui::FontWeight::MEDIUM)
                                    .text_color(p.label_primary)
                                    .child(goal.objective.clone()),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(8.))
                                    .child(badge(status_text, status_tone))
                                    .child(badge(format!("{}%", format_number(pct)), Tone::Muted)),
                            ),
                    )
                    .when(expanded, |this| {
                        this.child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(6.))
                                .text_xs()
                                .text_color(palette().label_caption)
                                .child(if goal.criteria.is_empty() {
                                    "Sem critérios publicados.".to_string()
                                } else {
                                    format!("Critérios: {}", goal.criteria.join(" · "))
                                })
                                .child(metrics_list(goal)),
                        )
                    })
            }))
    };

    panel(
        "Outros objetivos",
        Some(format!("{} publicados", state.goals.len()).into()),
        content,
    )
}

fn plan_panel(app: &Playground, state: &PlannerState, cx: &mut Context<Playground>) -> Div {
    let plan = &state.plan;
    let current = current_step_index(&plan.steps);

    let content = if plan.steps.is_empty() {
        empty_state("O planner ainda não definiu passos.")
    } else {
        div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .children(plan.steps.iter().enumerate().map(|(index, step)| {
                let key = format!("step:{}", step.id);
                let expanded = app.plan_expanded.contains(&key);
                let toggle_key = key.clone();
                let toggle_key_click = toggle_key.clone();
                let is_current = current == Some(index);
                let (status_text, status_tone) = status_label(&step.status);
                let p = palette();
                div()
                    .flex()
                    .flex_col()
                    .gap(px(6.))
                    .px(px(12.))
                    .py(px(10.))
                    .rounded(px(8.))
                    .border_1()
                    .border_color(if is_current {
                        p.state_business_primary
                    } else {
                        p.border_l2
                    })
                    .bg(if is_current {
                        p.bg_layer_2
                    } else {
                        p.card_fill
                    })
                    .cursor_pointer()
                    .id(("plan-step", index))
                    .tab_index(0)
                    .focus(focused)
                    .hover(|style| style.bg(palette().interactive_bg_hover))
                    .on_click(cx.listener(move |app, _event, _window, cx| {
                        app.toggle_plan_item(toggle_key_click.clone(), cx);
                    }))
                    .on_key_down(cx.listener(
                        move |app, event: &gpui::KeyDownEvent, _window, cx| {
                            if matches!(event.keystroke.key.as_str(), "enter" | "return" | "space")
                            {
                                app.toggle_plan_item(toggle_key.clone(), cx);
                            }
                        },
                    ))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(12.))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .size(px(22.))
                                    .rounded(px(4.))
                                    .bg(p.bg_layer_3)
                                    .text_xs()
                                    .font_weight(gpui::FontWeight::MEDIUM)
                                    .text_color(p.label_caption)
                                    .child(format!("{}", index + 1)),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .text_sm()
                                    .font_weight(if is_current {
                                        gpui::FontWeight::SEMIBOLD
                                    } else {
                                        gpui::FontWeight::MEDIUM
                                    })
                                    .text_color(p.label_primary)
                                    .child(step.title.clone()),
                            )
                            .child(badge(status_text, status_tone)),
                    )
                    .when(expanded, |this| {
                        this.child(div().text_xs().text_color(palette().label_caption).child(
                            if step.notes.is_empty() {
                                "Sem notas neste passo.".to_string()
                            } else {
                                step.notes.join(" · ")
                            },
                        ))
                    })
            }))
    };

    let subtitle = if plan.title.trim().is_empty() {
        "Passos em ordem".to_string()
    } else {
        plan.title.clone()
    };

    panel("Plano", Some(subtitle.into()), content)
}

fn tasks_panel(app: &Playground, state: &PlannerState, cx: &mut Context<Playground>) -> Div {
    let content = if state.todos.is_empty() {
        empty_state("Nenhuma tarefa publicada.")
    } else {
        div().flex().flex_col().gap(px(8.)).children(
            state
                .todos
                .iter()
                .enumerate()
                .map(|(index, todo)| task_row(app, todo, index, cx)),
        )
    };

    panel(
        "Tarefas",
        Some(format!("{} na lista", state.todos.len()).into()),
        content,
    )
}

fn task_row(
    app: &Playground,
    todo: &PlannerTodo,
    index: usize,
    cx: &mut Context<Playground>,
) -> gpui::Stateful<Div> {
    let key = format!("todo:{}", todo.id);
    let expanded = app.plan_expanded.contains(&key);
    let toggle_key = key.clone();
    let toggle_key_click = toggle_key.clone();
    let (status_text, status_tone) = status_label(&todo.status);
    let (priority_text, priority_tone) = priority_label(&todo.priority);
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
        .bg(if todo.status == "blocked" {
            p.state_error_wash
        } else {
            p.bg_layer_2
        })
        .cursor_pointer()
        .id(("plan-todo", index))
        .tab_index(0)
        .focus(focused)
        .hover(|style| style.bg(palette().interactive_bg_hover))
        .on_click(cx.listener(move |app, _event, _window, cx| {
            app.toggle_plan_item(toggle_key_click.clone(), cx);
        }))
        .on_key_down(
            cx.listener(move |app, event: &gpui::KeyDownEvent, _window, cx| {
                if matches!(event.keystroke.key.as_str(), "enter" | "return" | "space") {
                    app.toggle_plan_item(toggle_key.clone(), cx);
                }
            }),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(12.))
                .child(
                    div()
                        .w(px(4.))
                        .h(px(22.))
                        .rounded(px(2.))
                        .bg(status_tone.color()),
                )
                .child(
                    div()
                        .flex_1()
                        .text_sm()
                        .font_weight(gpui::FontWeight::MEDIUM)
                        .text_color(p.label_primary)
                        .child(todo.title.clone()),
                )
                .child(badge(status_text, status_tone))
                .child(badge(priority_text, priority_tone)),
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
                    .child(
                        todo.description
                            .clone()
                            .unwrap_or_else(|| "Sem descrição.".to_string()),
                    )
                    .child(if todo.dependencies.is_empty() {
                        "Sem dependências.".to_string()
                    } else {
                        format!("Dependências: {}", todo.dependencies.join(", "))
                    })
                    .child(if todo.tags.is_empty() {
                        "Sem etiquetas.".to_string()
                    } else {
                        format!("Etiquetas: {}", todo.tags.join(", "))
                    }),
            )
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::models::PlannerStep;

    #[test]
    fn status_labels_cover_the_planner_contract() {
        assert_eq!(status_label("pending").0, "Pendente");
        assert_eq!(status_label("in_progress").0, "Em andamento");
        assert_eq!(status_label("blocked").0, "Bloqueado");
        assert_eq!(status_label("done").0, "Concluído");
        assert_eq!(status_label("cancelled").0, "Cancelado");
        assert_eq!(status_label("outro").0, "Desconhecido");
        assert_eq!(status_label("").0, "Desconhecido");
    }

    #[test]
    fn status_tones_are_distinct_for_each_state() {
        assert_eq!(status_label("pending").1, Tone::Dim);
        assert_eq!(status_label("in_progress").1, Tone::Accent);
        assert_eq!(status_label("blocked").1, Tone::Error);
        assert_eq!(status_label("done").1, Tone::Ready);
        assert_eq!(status_label("cancelled").1, Tone::Muted);
    }

    #[test]
    fn priority_labels_cover_the_planner_contract() {
        assert_eq!(priority_label("low").0, "Baixa");
        assert_eq!(priority_label("normal").0, "Normal");
        assert_eq!(priority_label("high").0, "Alta");
        assert_eq!(priority_label("critical").0, "Crítica");
        assert_eq!(priority_label("").0, "Sem prioridade");
    }

    #[test]
    fn progress_accepts_ratio_and_percentage() {
        assert_eq!(progress_pct(0.0), 0.0);
        assert_eq!(progress_pct(0.4), 40.0);
        assert_eq!(progress_pct(1.0), 100.0);
        assert_eq!(progress_pct(40.0), 40.0);
        assert_eq!(progress_pct(140.0), 100.0);
        assert_eq!(progress_pct(-5.0), 0.0);
    }

    #[test]
    fn the_current_step_is_the_running_one() {
        let steps = vec![
            PlannerStep {
                id: "s1".into(),
                title: "Primeiro".into(),
                status: "done".into(),
                notes: Vec::new(),
            },
            PlannerStep {
                id: "s2".into(),
                title: "Segundo".into(),
                status: "in_progress".into(),
                notes: Vec::new(),
            },
        ];
        assert_eq!(current_step_index(&steps), Some(1));
        assert_eq!(current_step_index(&[]), None);
    }

    #[test]
    fn the_current_goal_follows_the_published_id() {
        let mut state = PlannerState::default();
        state.goals.push(PlannerGoal {
            id: "g1".into(),
            objective: "Primeiro objetivo".into(),
            status: "in_progress".into(),
            progress: 0.25,
            ..Default::default()
        });
        state.goals.push(PlannerGoal {
            id: "g2".into(),
            objective: "Segundo objetivo".into(),
            ..Default::default()
        });

        assert!(current_goal(&state).is_none());
        state.current_goal_id = Some("g2".into());
        assert_eq!(
            current_goal(&state).map(|goal| goal.objective.as_str()),
            Some("Segundo objetivo")
        );
    }

    #[test]
    fn numbers_are_formatted_without_decimal_noise() {
        assert_eq!(format_number(4.0), "4");
        assert_eq!(format_number(4.5), "4,5");
        assert_eq!(format_number(f64::NAN), "—");
    }
}
