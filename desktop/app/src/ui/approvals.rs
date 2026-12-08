use gpui::prelude::*;
use gpui::{Context, Div, ElementId, SharedString, StatefulInteractiveElement, div, px};

use crate::api::ApprovalDecisionInput;
use crate::api::models::{AgentQuestion, AnswerItem, Approval, QuestionSet};
use crate::app::{Playground, QuestionDraft};
use crate::host::HostApproval;
use crate::theme::{color, palette, radius};
use crate::ui::widgets::{Tone, badge, button, button_small, panel};

/// Estado de renderização de um retrato vindo do host.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SnapshotState {
    Loading,
    Empty,
    Error(String),
    Ready,
}

/// Estado do anel de foco usado nos itens acionáveis.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FocusRing {
    pub border: u32,
    pub background_alpha: f32,
}

/// Anel de foco visível para os itens acionáveis da seção.
pub fn focus_ring() -> FocusRing {
    FocusRing {
        border: color::ACCENT,
        background_alpha: 0.12,
    }
}

fn focused(style: gpui::StyleRefinement) -> gpui::StyleRefinement {
    let p = palette();
    style
        .border_color(p.state_business_primary)
        .bg(p.interactive_bg_hover)
}

/// Chave do handle de foco de um campo de texto livre.
pub fn focus_key(set_id: &str, question_id: &str) -> String {
    format!("{}::{}", set_id, question_id)
}

/// Estado de um retrato: carregando, vazio, erro ou com conteúdo.
pub fn snapshot_state<T>(items: Option<&[T]>, error: Option<&str>) -> SnapshotState {
    match (items, error) {
        (None, Some(error)) => SnapshotState::Error(error.to_string()),
        (None, None) => SnapshotState::Loading,
        (Some([]), _) => SnapshotState::Empty,
        (Some(_), _) => SnapshotState::Ready,
    }
}

/// Alterna uma opção selecionada respeitando `multiSelect`.
pub fn toggle_selection(selected: &mut Vec<String>, option: &str, multi_select: bool) {
    let position = selected.iter().position(|item| item == option);
    match (position, multi_select) {
        (Some(index), true) => {
            selected.remove(index);
        }
        (Some(_), false) => {
            selected.clear();
        }
        (None, true) => selected.push(option.to_string()),
        (None, false) => {
            selected.clear();
            selected.push(option.to_string());
        }
    }
}

/// Texto de prévia da resposta escolhida para uma pergunta.
pub fn preview_text(selected: &[String], custom: &str) -> String {
    let mut parts = Vec::new();
    if !selected.is_empty() {
        parts.push(selected.join(", "));
    }
    let custom = custom.trim();
    if !custom.is_empty() {
        parts.push(format!("texto livre: {}", custom));
    }
    if parts.is_empty() {
        "Nenhuma resposta selecionada".to_string()
    } else {
        parts.join(" · ")
    }
}

/// Monta as respostas de um conjunto de perguntas a partir do rascunho.
pub fn build_answers(set: &QuestionSet, draft: &QuestionDraft) -> Vec<AnswerItem> {
    set.questions
        .iter()
        .map(|question| {
            let answer = draft.answers.get(&question.id);
            let selected = answer
                .map(|answer| answer.selected.clone())
                .unwrap_or_default();
            let custom = answer
                .map(|answer| answer.custom.trim().to_string())
                .filter(|custom| !custom.is_empty());
            AnswerItem {
                id: question.id.clone(),
                selected,
                custom,
            }
        })
        .collect()
}

/// Rótulo da tool pendente.
pub fn approval_tool_label(approval: &Approval) -> String {
    if approval.tool.trim().is_empty() {
        "Tool sem nome".to_string()
    } else {
        approval.tool.clone()
    }
}

/// Rótulo da sessão de uma aprovação.
pub fn approval_session_label(approval: &Approval) -> String {
    match approval.session_id.as_deref().map(str::trim) {
        Some(session) if !session.is_empty() => format!("Sessão {}", session),
        _ => "Sessão desconhecida".to_string(),
    }
}

/// Argumentos da tool aguardando decisão (prévia da chamada).
pub fn approval_arguments(approval: &Approval) -> String {
    match &approval.arguments {
        serde_json::Value::Null => String::new(),
        serde_json::Value::String(text) => text.clone(),
        other => other.to_string(),
    }
}

/// Rótulo do cabeçalho de uma pergunta.
pub fn question_header(question: &AgentQuestion) -> String {
    match question.header.as_deref().map(str::trim) {
        Some(header) if !header.is_empty() => header.to_string(),
        _ => "Pergunta do agente".to_string(),
    }
}

/// Texto exibido no campo de texto livre.
pub fn custom_placeholder(question: &AgentQuestion) -> String {
    if question.options.is_empty() {
        "Escreva sua resposta…".to_string()
    } else {
        "Ou escreva uma resposta livre…".to_string()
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

/// Seção Aprovações: tools pendentes e perguntas do agente.
pub fn render(app: &Playground, cx: &mut Context<Playground>) -> Div {
    let stale: Vec<Div> = [
        app.approvals_error.as_deref(),
        app.questions_error.as_deref(),
    ]
    .into_iter()
    .flatten()
    .map(stale_notice)
    .collect();

    div()
        .flex()
        .flex_col()
        .gap(px(14.))
        .children(stale)
        .child(approvals_panel(app, cx))
        .child(questions_panel(app, cx))
}

/// Rótulo amigável para nível de risco de uma aprovação.
pub fn risk_level_badge(risk: Option<&str>, tool: &str) -> (&'static str, Tone) {
    let lower_risk = risk.unwrap_or("").trim().to_lowercase();
    match lower_risk.as_str() {
        "read" => ("Leitura", Tone::Muted),
        "edit" => ("Edição", Tone::Busy),
        "command" => ("Comando", Tone::Busy),
        "destructive" => ("Destrutivo", Tone::Error),
        _ => {
            let lower = tool.to_lowercase();
            if lower.contains("delete") || lower.contains("remove") || lower.contains("drop") {
                ("Destrutivo", Tone::Error)
            } else if lower.contains("bash") || lower.contains("shell") || lower.contains("exec") || lower.contains("run") {
                ("Comando", Tone::Busy)
            } else if lower.contains("edit") || lower.contains("write") || lower.contains("patch") {
                ("Edição", Tone::Busy)
            } else {
                ("Leitura", Tone::Muted)
            }
        }
    }
}

/// Título em linguagem natural de uma ferramenta quando `human_title` não foi enviado.
pub fn fallback_human_title(tool: &str) -> String {
    let lower = tool.trim().to_lowercase();
    if lower.contains("bash") || lower.contains("shell") || lower.contains("command") || lower.contains("exec") {
        "Executar comando no terminal".to_string()
    } else if lower.contains("edit") || lower.contains("patch") || lower.contains("replace") {
        "Editar arquivo".to_string()
    } else if lower.contains("write") || lower.contains("create_file") {
        "Criar ou sobrescrever arquivo".to_string()
    } else if lower.contains("delete") || lower.contains("remove") {
        "Remover arquivo".to_string()
    } else if lower.contains("read") || lower.contains("view") || lower.contains("list") {
        "Ler arquivos do projeto".to_string()
    } else if lower.contains("search") || lower.contains("grep") || lower.contains("glob") {
        "Pesquisar no código".to_string()
    } else if lower.contains("web") || lower.contains("fetch") || lower.contains("http") {
        "Consultar recurso web".to_string()
    } else if tool.trim().is_empty() {
        "Ação do agente".to_string()
    } else {
        format!("Usar {}", tool.trim())
    }
}

fn extract_preview_and_target(args_value: Option<&serde_json::Value>, raw_args: &str) -> (Option<String>, Option<String>) {
    if let Some(val) = args_value {
        let target = val
            .get("path")
            .or_else(|| val.get("file_path"))
            .or_else(|| val.get("file"))
            .or_else(|| val.get("target"))
            .or_else(|| val.get("url"))
            .and_then(|v| v.as_str())
            .map(str::to_owned);
        let preview = val
            .get("command")
            .or_else(|| val.get("cmd"))
            .or_else(|| val.get("patch"))
            .or_else(|| val.get("diff"))
            .or_else(|| val.get("new_string"))
            .or_else(|| val.get("content"))
            .and_then(|v| v.as_str())
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        return (target, preview);
    }
    if let Ok(parsed) = serde_json::from_str::<serde_json::Value>(raw_args) {
        return extract_preview_and_target(Some(&parsed), raw_args);
    }
    (None, None)
}

/// Renderiza o cartão unificado de aprovação em linguagem natural (usado inline na conversa e na rightbar).
#[allow(clippy::too_many_arguments)]
pub fn natural_approval_card(
    app: &Playground,
    id: &str,
    tool: &str,
    session_label: Option<String>,
    human_title: Option<&str>,
    human_description: Option<&str>,
    target: Option<&str>,
    risk_level: Option<&str>,
    diff_stats: Option<(usize, usize)>,
    raw_json: String,
    args_value: Option<&serde_json::Value>,
    inline_prominent: bool,
    cx: &mut Context<Playground>,
) -> Div {
    let p = palette();
    let title = human_title
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| fallback_human_title(tool));
    let (inferred_target, preview_text) = extract_preview_and_target(args_value, &raw_json);
    let target_str = target
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .or(inferred_target);
    let desc = human_description
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| match &target_str {
            Some(t) => format!("O agente solicita permissão para agir sobre `{}`.", t),
            None => format!("O agente solicita permissão para executar `{}`.", tool),
        });
    let (risk_label, risk_tone) = risk_level_badge(risk_level, tool);
    let show_raw = app.show_raw_approval_json.contains(id);

    let approve_id = id.to_string();
    let session_id = id.to_string();
    let deny_id = id.to_string();
    let raw_toggle_id = id.to_string();
    let id_for_toggle = SharedString::from(format!(
        "approval-raw-toggle-{}-{}",
        if inline_prominent { "inline" } else { "dock" },
        id
    ));

    let mut card = div()
        .flex()
        .flex_col()
        .rounded(px(if inline_prominent { radius::XL } else { radius::MD }))
        .border_1()
        .border_color(if inline_prominent {
            p.approval_amber
        } else {
            p.border_l3
        })
        .bg(if inline_prominent {
            p.card_fill
        } else {
            p.bg_layer_2
        })
        .overflow_hidden();

    // Header strip
    let mut header = div()
        .flex()
        .items_center()
        .justify_between()
        .gap(px(10.))
        .px(px(14.))
        .py(px(9.))
        .bg(p.approval_amber_wash)
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .min_w_0()
                .flex_1()
                .child(
                    div()
                        .text_size(px(13.))
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_color(p.label_primary)
                        .truncate()
                        .child(title),
                )
                .when_some(session_label, |this, s| {
                    this.child(
                        div()
                            .text_xs()
                            .text_color(p.label_caption)
                            .truncate()
                            .child(s),
                    )
                }),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(6.))
                .flex_none()
                .when_some(diff_stats, |this, (added, removed)| {
                    this.child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(4.))
                            .px(px(6.))
                            .py(px(2.))
                            .rounded(px(radius::XS))
                            .bg(p.bg_layer_1)
                            .font_family("monospace")
                            .text_size(px(11.))
                            .child(div().text_color(p.diff_add_fg).child(format!("+{added}")))
                            .child(div().text_color(p.diff_del_fg).child(format!("-{removed}"))),
                    )
                })
                .child(badge(risk_label, risk_tone)),
        );
    if !inline_prominent {
        header = header.border_b_1().border_color(p.border_l1);
    }
    card = card.child(header);

    // Body: natural description + target pill + preview + collapsible JSON
    let mut body = div()
        .flex()
        .flex_col()
        .gap(px(8.))
        .px(px(14.))
        .py(px(12.))
        .child(
            div()
                .text_sm()
                .line_height(px(20.))
                .text_color(p.label_primary)
                .child(desc),
        );

    if let Some(target_val) = target_str {
        body = body.child(
            div()
                .flex()
                .items_center()
                .gap(px(6.))
                .child(
                    div()
                        .text_xs()
                        .text_color(p.label_caption)
                        .child("Alvo:"),
                )
                .child(
                    div()
                        .px(px(8.))
                        .py(px(3.))
                        .rounded(px(radius::XS))
                        .bg(p.bg_layer_1)
                        .border_1()
                        .border_color(p.border_l2)
                        .font_family("monospace")
                        .text_xs()
                        .text_color(p.label_primary)
                        .truncate()
                        .child(target_val),
                ),
        );
    }

    if let Some(preview) = preview_text {
        let truncated_preview: String = preview.chars().take(600).collect();
        body = body.child(
            div()
                .id(SharedString::from(format!(
                    "approval-preview-{}-{}",
                    if inline_prominent { "inline" } else { "dock" },
                    id
                )))
                .max_h(px(140.))
                .overflow_y_scroll()
                .px(px(10.))
                .py(px(8.))
                .rounded(px(radius::SM))
                .bg(p.markdown_code_block)
                .border_1()
                .border_color(p.border_l1)
                .font_family("monospace")
                .text_xs()
                .line_height(px(17.))
                .text_color(p.label_secondary)
                .child(truncated_preview),
        );
    }

    if !raw_json.trim().is_empty() {
        body = body.child(
            div()
                .flex()
                .flex_col()
                .gap(px(6.))
                .child(
                    div()
                        .id(id_for_toggle)
                        .cursor_pointer()
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .text_xs()
                        .text_color(p.label_caption)
                        .hover(|style| style.text_color(palette().label_primary))
                        .on_click(cx.listener(move |app, _event, _window, cx| {
                            if !app.show_raw_approval_json.remove(&raw_toggle_id) {
                                app.show_raw_approval_json.insert(raw_toggle_id.clone());
                            }
                            cx.notify();
                        }))
                        .child(if show_raw { "▾" } else { "▸" })
                        .child("Detalhes técnicos (JSON)"),
                )
                .when(show_raw, |this| {
                    this.child(
                        div()
                            .id(SharedString::from(format!(
                                "approval-raw-json-{}-{}",
                                if inline_prominent { "inline" } else { "dock" },
                                id
                            )))
                            .max_h(px(150.))
                            .overflow_y_scroll()
                            .px(px(10.))
                            .py(px(8.))
                            .rounded(px(radius::SM))
                            .bg(p.markdown_code_block)
                            .border_1()
                            .border_color(p.border_l1)
                            .font_family("monospace")
                            .text_xs()
                            .text_color(p.label_tertiary)
                            .child(raw_json.clone()),
                    )
                }),
        );
    }

    card = card.child(body);

    // Actions row: Aprovar | Sempre nesta sessão | Recusar
    let actions = div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap(px(8.))
        .px(px(14.))
        .pb(px(12.))
        .child(button_small(
            "Aprovar",
            true,
            cx.listener(move |app, _event, _window, cx| {
                if !approve_id.is_empty() {
                    app.resolve_approval_decision(
                        approve_id.clone(),
                        ApprovalDecisionInput::Approve,
                        cx,
                    );
                } else {
                    app.resolve_approval(true, cx);
                }
            }),
        ))
        .child(button_small(
            "Sempre nesta sessão",
            false,
            cx.listener(move |app, _event, _window, cx| {
                if !session_id.is_empty() {
                    app.resolve_approval_decision(
                        session_id.clone(),
                        ApprovalDecisionInput::AllowSession,
                        cx,
                    );
                } else {
                    app.resolve_approval(true, cx);
                }
            }),
        ))
        .child(button_small(
            "Recusar",
            false,
            cx.listener(move |app, _event, _window, cx| {
                if !deny_id.is_empty() {
                    app.resolve_approval_decision(
                        deny_id.clone(),
                        ApprovalDecisionInput::Deny,
                        cx,
                    );
                } else {
                    app.resolve_approval(false, cx);
                }
            }),
        ));

    card.child(actions)
}

/// Renderiza um cartão inline na conversa a partir de `HostApproval`.
pub fn render_host_approval_card(
    app: &Playground,
    approval: &HostApproval,
    cx: &mut Context<Playground>,
) -> Div {
    let pretty_json = serde_json::from_str::<serde_json::Value>(&approval.arguments)
        .ok()
        .and_then(|v| serde_json::to_string_pretty(&v).ok())
        .unwrap_or_else(|| approval.arguments.clone());
    natural_approval_card(
        app,
        &approval.id,
        &approval.tool,
        None,
        approval.human_title.as_deref(),
        approval.human_description.as_deref(),
        approval.target.as_deref(),
        approval.risk_level.as_deref(),
        approval.diff_stats,
        pretty_json,
        None,
        true,
        cx,
    )
}

fn approvals_panel(app: &Playground, cx: &mut Context<Playground>) -> Div {
    let content = match snapshot_state(app.approvals.as_deref(), app.approvals_error.as_deref()) {
        SnapshotState::Loading => loading("Carregando aprovações…"),
        SnapshotState::Error(error) => error_state(&format!(
            "Não foi possível consultar as aprovações: {}",
            error
        )),
        SnapshotState::Empty => empty_state("Nenhuma tool aguardando aprovação."),
        SnapshotState::Ready => div().flex().flex_col().gap(px(8.)).children(
            app.approvals
                .as_deref()
                .unwrap_or_default()
                .iter()
                .enumerate()
                .map(|(index, approval)| approval_card(app, approval, index, cx)),
        ),
    };

    panel(
        "Aprovações de tools",
        Some(
            app.approvals
                .as_ref()
                .map(|approvals| format!("{} pendentes", approvals.len()).into())
                .unwrap_or_else(|| "Decisões do agente".into()),
        ),
        content,
    )
}

fn approval_card(
    app: &Playground,
    approval: &Approval,
    index: usize,
    cx: &mut Context<Playground>,
) -> Div {
    let raw_json = serde_json::to_string_pretty(&approval.arguments).unwrap_or_default();
    let session_hint = format!("{} · #{}", approval_session_label(approval), index + 1);
    natural_approval_card(
        app,
        &approval.id,
        &approval.tool,
        Some(session_hint),
        approval.human_title.as_deref(),
        approval.human_description.as_deref(),
        approval.target.as_deref(),
        approval.risk_level.as_deref(),
        approval.diff_stats,
        raw_json,
        Some(&approval.arguments),
        false,
        cx,
    )
}

fn questions_panel(app: &Playground, cx: &mut Context<Playground>) -> Div {
    let content = match snapshot_state(app.questions.as_deref(), app.questions_error.as_deref()) {
        SnapshotState::Loading => loading("Carregando perguntas do agente…"),
        SnapshotState::Error(error) => error_state(&format!(
            "Não foi possível consultar as perguntas: {}",
            error
        )),
        SnapshotState::Empty => empty_state("Nenhuma pergunta aguardando resposta."),
        SnapshotState::Ready => div().flex().flex_col().gap(px(12.)).children(
            app.questions
                .as_deref()
                .unwrap_or_default()
                .iter()
                .map(|set| question_set_card(app, set, cx)),
        ),
    };

    panel(
        "Perguntas do agente",
        Some(
            app.questions
                .as_ref()
                .map(|sets| format!("{} conjuntos", sets.len()).into())
                .unwrap_or_else(|| "Respostas pendentes".into()),
        ),
        content,
    )
}

fn question_set_card(app: &Playground, set: &QuestionSet, cx: &mut Context<Playground>) -> Div {
    let draft = app
        .question_drafts
        .get(&set.id)
        .cloned()
        .unwrap_or_default();
    let answers = build_answers(set, &draft);
    let answered = answers.iter().any(|answer| {
        !answer.selected.is_empty()
            || !answer
                .custom
                .as_deref()
                .unwrap_or_default()
                .trim()
                .is_empty()
    });
    let set_id = set.id.clone();
    let p = palette();

    div()
        .flex()
        .flex_col()
        .gap(px(12.))
        .px(px(12.))
        .py(px(12.))
        .rounded(px(8.))
        .border_1()
        .border_color(p.border_l2)
        .bg(p.bg_layer_2)
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap(px(12.))
                .child(
                    div()
                        .text_sm()
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_color(p.label_primary)
                        .child(format!("Perguntas da sessão {}", set.session_id)),
                )
                .child(badge(
                    if answered { "Respondido" } else { "Aguardando" },
                    if answered { Tone::Ready } else { Tone::Busy },
                )),
        )
        .children(
            set.questions
                .iter()
                .map(|question| question_block(app, set, question, cx)),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(8.))
                .px(px(10.))
                .py(px(9.))
                .rounded(px(7.))
                .bg(p.card_fill)
                .child(
                    div()
                        .text_xs()
                        .text_color(p.label_caption)
                        .child("Prévia da resposta"),
                )
                .child(
                    div()
                        .text_sm()
                        .text_color(p.label_primary)
                        .child(preview_text(
                            &answers
                                .iter()
                                .flat_map(|answer| answer.selected.iter().cloned())
                                .collect::<Vec<String>>(),
                            &answers
                                .iter()
                                .filter_map(|answer| answer.custom.clone())
                                .collect::<Vec<String>>()
                                .join(" "),
                        )),
                ),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .child(button(
                    "Responder",
                    answered,
                    cx.listener(move |app, _event, _window, cx| {
                        app.submit_question_answer(&set_id, cx)
                    }),
                ))
                .child(badge(
                    format!("{} pergunta(s)", set.questions.len()),
                    Tone::Muted,
                )),
        )
}

fn question_block(
    app: &Playground,
    set: &QuestionSet,
    question: &AgentQuestion,
    cx: &mut Context<Playground>,
) -> Div {
    let draft = app
        .question_drafts
        .get(&set.id)
        .cloned()
        .unwrap_or_default();
    let answer = draft.answers.get(&question.id).cloned().unwrap_or_default();
    let selected = answer.selected.clone();
    let custom = answer.custom.clone();
    let set_id = set.id.clone();
    let multi_select = question.multi_select;
    let p = palette();

    div()
        .flex()
        .flex_col()
        .gap(px(8.))
        .px(px(10.))
        .py(px(10.))
        .rounded(px(7.))
        .bg(p.card_fill)
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .child(
                    div()
                        .text_xs()
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_color(p.label_caption)
                        .child(question_header(question)),
                )
                .child(badge(
                    if question.multi_select {
                        "Múltipla escolha"
                    } else {
                        "Escolha única"
                    },
                    Tone::Api,
                )),
        )
        .child(
            div()
                .text_sm()
                .font_weight(gpui::FontWeight::MEDIUM)
                .text_color(p.label_primary)
                .child(question.question.clone()),
        )
        .children(
            question
                .options
                .iter()
                .enumerate()
                .map(|(option_index, option)| {
                    let is_selected = selected.iter().any(|item| item == option);
                    let click_set = set_id.clone();
                    let click_question = question.id.clone();
                    let click_option = option.clone();
                    let key_set = set_id.clone();
                    let key_question = question.id.clone();
                    let key_option = option.clone();
                    let p = palette();
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .px(px(10.))
                        .py(px(7.))
                        .rounded(px(7.))
                        .border_1()
                        .border_color(if is_selected {
                            p.state_business_primary
                        } else {
                            p.border_l2
                        })
                        .bg(if is_selected {
                            p.sidebar_nav_item_active
                        } else {
                            p.bg_layer_2
                        })
                        .cursor_pointer()
                        .id(ElementId::from(SharedString::from(format!(
                            "approval-option-{}-{}-{}",
                            set.id, question.id, option_index
                        ))))
                        .tab_index(0)
                        .focus(focused)
                        .hover(|style| style.bg(palette().interactive_bg_hover))
                        .on_click(cx.listener(move |app, _event, _window, cx| {
                            app.toggle_question_option(
                                &click_set,
                                &click_question,
                                &click_option,
                                multi_select,
                                cx,
                            );
                        }))
                        .on_key_down(cx.listener(
                            move |app, event: &gpui::KeyDownEvent, _window, cx| {
                                if matches!(
                                    event.keystroke.key.as_str(),
                                    "enter" | "return" | "space"
                                ) {
                                    app.toggle_question_option(
                                        &key_set,
                                        &key_question,
                                        &key_option,
                                        multi_select,
                                        cx,
                                    );
                                }
                            },
                        ))
                        .child(if multi_select {
                            crate::ui::widgets::checkbox_box(is_selected)
                        } else {
                            crate::ui::widgets::radio_dot(is_selected)
                        })
                        .child(
                            div()
                                .text_sm()
                                .text_color(p.label_primary)
                                .child(option.clone()),
                        )
                }),
        )
        .child(custom_field(app, set, question, &custom, cx))
}

fn custom_field(
    app: &Playground,
    set: &QuestionSet,
    question: &AgentQuestion,
    custom: &str,
    cx: &mut Context<Playground>,
) -> Div {
    let key = focus_key(&set.id, &question.id);
    let handle = app.question_focuses.get(&key).cloned();
    let set_id = set.id.clone();
    let question_id = question.id.clone();
    let focus_set = set.id.clone();
    let focus_question = question.id.clone();
    let field_id = set.id.clone();
    let field_question = question.id.clone();

    let p = palette();
    let field = div()
        .flex_1()
        .min_w_0()
        .px(px(10.))
        .py(px(8.))
        .rounded(px(7.))
        .border_1()
        .border_color(p.border_l2)
        .bg(p.bg_layer_2)
        .text_sm()
        .text_color(p.label_primary)
        .child(if custom.trim().is_empty() {
            div()
                .text_color(p.label_caption)
                .child(custom_placeholder(question))
        } else {
            div().child(custom.to_string())
        })
        .id(ElementId::from(SharedString::from(format!(
            "approval-custom-{}-{}",
            field_id, field_question
        ))))
        .tab_index(0)
        .focus(focused);

    let field = match handle {
        Some(handle) => field
            .track_focus(&handle)
            .on_click(cx.listener(move |app, _event, window, _cx| {
                app.focus_question_custom(&focus_set, &focus_question, window);
            }))
            .on_key_down(
                cx.listener(move |app, event: &gpui::KeyDownEvent, _window, cx| {
                    app.on_question_key(event, &set_id, &question_id, cx);
                }),
            ),
        None => field,
    };

    div()
        .flex()
        .flex_col()
        .gap(px(4.))
        .child(
            div()
                .text_xs()
                .text_color(palette().label_caption)
                .child("Resposta livre"),
        )
        .child(field)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::DraftAnswer;

    fn sample_question() -> AgentQuestion {
        AgentQuestion {
            id: "q1".to_string(),
            question: "Como seguir?".to_string(),
            header: Some("Continuação".to_string()),
            options: vec!["Sim".to_string(), "Não".to_string()],
            multi_select: false,
        }
    }

    #[test]
    fn snapshot_states_cover_loading_empty_error_and_ready() {
        assert_eq!(
            snapshot_state::<Approval>(None, None),
            SnapshotState::Loading
        );
        assert_eq!(
            snapshot_state::<Approval>(Some(&[]), None),
            SnapshotState::Empty
        );
        assert_eq!(
            snapshot_state::<Approval>(None, Some("500")),
            SnapshotState::Error("500".to_string())
        );
        let ready = vec![Approval::default()];
        assert_eq!(snapshot_state(Some(&ready), None), SnapshotState::Ready);
    }

    #[test]
    fn single_choice_keeps_only_one_option() {
        let mut selected = Vec::new();
        toggle_selection(&mut selected, "Sim", false);
        assert_eq!(selected, vec!["Sim".to_string()]);
        toggle_selection(&mut selected, "Não", false);
        assert_eq!(selected, vec!["Não".to_string()]);
        toggle_selection(&mut selected, "Não", false);
        assert!(selected.is_empty());
    }

    #[test]
    fn multi_choice_accumulates_options() {
        let mut selected = Vec::new();
        toggle_selection(&mut selected, "Sim", true);
        toggle_selection(&mut selected, "Não", true);
        assert_eq!(selected, vec!["Sim".to_string(), "Não".to_string()]);
        toggle_selection(&mut selected, "Sim", true);
        assert_eq!(selected, vec!["Não".to_string()]);
    }

    #[test]
    fn preview_describes_the_current_answer() {
        assert_eq!(preview_text(&[], ""), "Nenhuma resposta selecionada");
        assert_eq!(
            preview_text(&["Sim".to_string()], "amanhã"),
            "Sim · texto livre: amanhã"
        );
    }

    #[test]
    fn answers_are_built_from_the_draft() {
        let set = QuestionSet {
            id: "set1".to_string(),
            session_id: "s1".to_string(),
            questions: vec![sample_question()],
        };
        let mut draft = QuestionDraft::default();
        draft.answers.insert(
            "q1".to_string(),
            DraftAnswer {
                selected: vec!["Sim".to_string()],
                custom: "depois".to_string(),
            },
        );

        let answers = build_answers(&set, &draft);

        assert_eq!(answers.len(), 1);
        assert_eq!(answers[0].id, "q1");
        assert_eq!(answers[0].selected, vec!["Sim".to_string()]);
        assert_eq!(answers[0].custom.as_deref(), Some("depois"));
    }

    #[test]
    fn focus_ring_uses_the_accent_token() {
        let ring = focus_ring();
        assert_eq!(ring.border, color::ACCENT);
        assert_ne!(ring.border, color::LINE);
        assert!(ring.background_alpha > 0.0);
    }

    #[test]
    fn labels_have_fallbacks_for_partial_contracts() {
        let approval = Approval::default();
        assert_eq!(approval_tool_label(&approval), "Tool sem nome");
        assert_eq!(approval_session_label(&approval), "Sessão desconhecida");

        let question = AgentQuestion {
            header: Some("  ".to_string()),
            ..sample_question()
        };
        assert_eq!(question_header(&question), "Pergunta do agente");
        assert_eq!(
            custom_placeholder(&sample_question()),
            "Ou escreva uma resposta livre…"
        );
    }
}
