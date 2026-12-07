//! Conversa da sessão ativa no visual do dsh (spec §5): header de 76px com
//! alternador Conversa/Trajetória, herói com compositor e chip do workspace,
//! transcript com Markdown/raciocínio e rows de tool agrupáveis, aprovações e
//! perguntas inline, e compositor ancorado embaixo.

use std::cell::RefCell;
use std::collections::HashSet;
use std::sync::{Mutex, OnceLock};

use gpui::prelude::*;
use gpui::{
    Animation, AnimationExt, ClipboardItem, Context, Div, ElementId, ScrollHandle, SharedString,
    StatefulInteractiveElement, Window, div, px,
};

use crate::api::models::QuestionSet;
use crate::app::{Playground, RightbarTab, TurnStats, estimate_tokens};
use crate::host::{HostApproval, HostEvent, HostMessage};
use crate::theme::{color, palette, radius};
use crate::ui::icons::{self, IconKind};
use crate::ui::layout::RightbarMode;
use crate::ui::motion::{
    DURATION_FAST, DURATION_NORMAL, ease_out_emil, shadow_cream_glow, stagger_progress,
};

/// Modo de visualização do painel central da sessão.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum ConversationView {
    Chat,
    Trajectory,
}

thread_local! {
    static ACTIVE_VIEW: RefCell<ConversationView> = const { RefCell::new(ConversationView::Chat) };
}

fn active_view() -> ConversationView {
    ACTIVE_VIEW.with(|cell| *cell.borrow())
}

fn set_active_view(view: ConversationView) {
    ACTIVE_VIEW.with(|cell| *cell.borrow_mut() = view);
}

/// Calcula `(column_max_w, user_bubble_max_w)` em pixels a partir da largura do centro.
///
/// Ocupa a largura útil da tela sem desperdiçar laterais em monitores largos,
/// mantendo legibilidade confortável até `1180px`.
pub fn conversation_widths(center_width: f32) -> (f32, f32) {
    let horizontal_pad = if center_width < 640.0 { 14.0 } else { 20.0 };
    let column_max_w = (center_width - horizontal_pad * 2.0).clamp(240.0, 1180.0);
    let user_bubble_max_w = (column_max_w * 0.72).clamp(220.0, 740.0);
    (column_max_w, user_bubble_max_w)
}

/// Espaçamento entre itens do transcript (spec §3): 4px no mesmo turno,
/// 12px na resposta, 16px pós-input e 44px entre turnos. Uma mensagem de
/// usuário abre um novo turno.
fn turn_gap(previous: Option<&str>, role: &str) -> f32 {
    match (previous, role) {
        (None, _) => 0.0,
        (Some("user"), "assistant") => 12.0,
        (Some("user"), "user") => 4.0,
        (_, "user") => 44.0,
        (Some("assistant"), "tool") | (Some("tool"), "tool") => 4.0,
        _ => 12.0,
    }
}

/// Cartões de tool e grupos expandidos, indexados por chave.
fn expanded_tools() -> &'static Mutex<HashSet<String>> {
    static EXPANDED: OnceLock<Mutex<HashSet<String>>> = OnceLock::new();
    EXPANDED.get_or_init(|| Mutex::new(HashSet::new()))
}

fn tool_key(session: &str, index: usize) -> String {
    format!("{}::{}", session, index)
}

fn is_tool_expanded(key: &str) -> bool {
    expanded_tools()
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .contains(key)
}

/// Alterna a expansão de um cartão de tool e devolve o novo estado.
fn toggle_tool_expanded(key: &str) -> bool {
    let mut set = expanded_tools()
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    if set.remove(key) {
        false
    } else {
        set.insert(key.to_string());
        true
    }
}

/// Estado de rolagem do transcript (handle + modo "seguir o fim").
struct TranscriptScroll {
    handle: ScrollHandle,
    following: bool,
}

thread_local! {
    static TRANSCRIPT_SCROLL: RefCell<Option<TranscriptScroll>> = const { RefCell::new(None) };
}

fn with_transcript_scroll<R>(f: impl FnOnce(&mut TranscriptScroll) -> R) -> Option<R> {
    TRANSCRIPT_SCROLL.with(|cell| {
        let mut slot = cell.try_borrow_mut().ok()?;
        let state = slot.get_or_insert_with(|| TranscriptScroll {
            handle: ScrollHandle::new(),
            following: true,
        });
        Some(f(state))
    })
}

/// Força a rolagem do transcript para o fim após o envio de uma mensagem.
pub fn scroll_to_bottom() {
    with_transcript_scroll(|state| {
        state.following = true;
        state.handle.scroll_to_bottom();
    });
}

/// Rola para o fim apenas se o usuário não tiver rolado manualmente para cima.
pub fn scroll_if_following() {
    with_transcript_scroll(|state| {
        if state.following {
            state.handle.scroll_to_bottom();
        }
    });
}

/// Formata milissegundos em duração curta (`0,8s`, `2,4s` ou `1m 12s`).
pub fn format_elapsed_s(ms: u64) -> String {
    if ms < 60_000 {
        let tenths = (ms as f64 / 100.0).round() / 10.0;
        format!("{:.1}s", tenths).replace('.', ",")
    } else {
        let secs = ms / 1000;
        format!("{}m {:02}s", secs / 60, secs % 60)
    }
}

/// Formata a linha de telemetria exibida abaixo de um turno concluído.
pub fn format_turn_stats(stats: &TurnStats) -> String {
    let mut parts = vec![format!(
        "Concluído em {}",
        format_elapsed_s(stats.duration_ms)
    )];
    if let Some(ttft) = stats.ttft_ms {
        parts.push(format!("TTFT {}", format_elapsed_s(ttft)));
    }
    if stats.output_tokens > 0 {
        parts.push(format!("~{} tok", stats.output_tokens));
        if stats.duration_ms >= 250 {
            let tps =
                (stats.output_tokens as f64 / (stats.duration_ms as f64 / 1000.0)).round() as usize;
            if tps > 0 {
                parts.push(format!("{} tok/s", tps));
            }
        }
    }
    if stats.tool_calls > 0 {
        parts.push(format!(
            "{} tool{}",
            stats.tool_calls,
            if stats.tool_calls == 1 { "" } else { "s" }
        ));
    }
    parts.join(" · ")
}

/// Rótulo legível do papel de uma mensagem.
fn role_label(role: &str) -> &'static str {
    match role {
        "user" => "Você",
        "assistant" => "Assistente",
        "tool" => "Ferramenta",
        "system" => "Sistema",
        _ => "Mensagem",
    }
}

/// Ícone especializado por tipo de ferramenta (paridade `ui-tool`).
pub fn tool_icon(name: &str) -> &'static str {
    let lower = name.to_lowercase();
    if lower.contains("read") || lower.contains("view") || lower.contains("list") {
        "▤"
    } else if lower.contains("write")
        || lower.contains("edit")
        || lower.contains("patch")
        || lower.contains("replace")
    {
        "✎"
    } else if lower.contains("bash") || lower.contains("shell") || lower.contains("terminal") {
        "❯"
    } else if lower.contains("search") || lower.contains("grep") || lower.contains("glob") {
        "⌕"
    } else if lower.contains("web") || lower.contains("fetch") || lower.contains("http") {
        "◎"
    } else {
        "⚙"
    }
}

/// Ícone vetorial especializado por tipo de ferramenta.
pub fn tool_icon_kind(name: &str) -> IconKind {
    let lower = name.to_lowercase();
    if lower.contains("write")
        || lower.contains("edit")
        || lower.contains("patch")
        || lower.contains("replace")
    {
        IconKind::Edit
    } else if lower.contains("bash")
        || lower.contains("shell")
        || lower.contains("terminal")
        || lower.contains("command")
        || lower.contains("run_")
    {
        IconKind::Terminal
    } else if lower.contains("search") || lower.contains("grep") || lower.contains("glob") {
        IconKind::Search
    } else if lower.contains("read")
        || lower.contains("view")
        || lower.contains("list")
        || lower.contains("dir")
        || lower.contains("file")
    {
        IconKind::Folder
    } else {
        IconKind::Gear
    }
}

/// Nome da ferramenta quando o texto da mensagem é um JSON com `tool`/`name`.
fn tool_name(text: &str) -> Option<String> {
    let value = serde_json::from_str::<serde_json::Value>(text).ok()?;
    for field in ["tool", "name", "toolName"] {
        if let Some(name) = value.get(field).and_then(|value| value.as_str()) {
            if !name.trim().is_empty() {
                return Some(name.to_string());
            }
        }
    }
    None
}

/// Resumo de uma linha do cartão de tool (primeira linha, truncada).
fn tool_summary(text: &str) -> String {
    let first = text.lines().next().unwrap_or_default().trim();
    let mut summary: String = first.chars().take(120).collect();
    if first.chars().count() > 120 {
        summary.push('…');
    }
    if summary.is_empty() {
        "Chamada sem detalhes".to_string()
    } else {
        summary
    }
}

/// Título e resumo de um evento de tool do stream SSE.
fn tool_event_parts(event: &HostEvent) -> (String, String) {
    let title = event
        .data
        .get("tool")
        .or_else(|| event.data.get("name"))
        .and_then(|value| value.as_str())
        .unwrap_or(event.kind.as_str())
        .to_string();
    let body = serde_json::to_string(&event.data).unwrap_or_default();
    (title, tool_summary(&body))
}

/// Cor do dot de estado de um evento de tool: azul enquanto em curso, verde
/// quando concluído, terciário nos demais.
fn tool_event_dot(kind: &str) -> u32 {
    let lowered = kind.to_lowercase();
    if lowered.contains("result") || lowered.contains("done") || lowered.contains("end") {
        color::STATE_SUCCESS
    } else if lowered.contains("call") || lowered.contains("start") || lowered.contains("begin") {
        color::BUSINESS_PRIMARY
    } else {
        color::LABEL_TERTIARY
    }
}

/// Cor resolvida da paleta ativa para o ponto do evento de tool.
fn tool_event_dot_color(kind: &str) -> gpui::Rgba {
    let p = palette();
    let lowered = kind.to_lowercase();
    if lowered.contains("result") || lowered.contains("done") || lowered.contains("end") {
        p.state_success
    } else if lowered.contains("call") || lowered.contains("start") || lowered.contains("begin") {
        p.state_business_primary
    } else {
        p.label_tertiary
    }
}

/// Formata o diretório de trabalho atual com `~` para a home do usuário.
pub fn workspace_display_path() -> String {
    let Ok(cwd) = std::env::current_dir() else {
        return "Workspace local".to_string();
    };
    let raw = cwd.to_string_lossy().to_string();
    if let Some(home) = std::env::var_os("HOME") {
        let home_str = home.to_string_lossy().to_string();
        if !home_str.is_empty() && raw.starts_with(&home_str) {
            let suffix = raw[home_str.len()..].trim_start_matches('/');
            return if suffix.is_empty() {
                "~".to_string()
            } else {
                format!("~/{}", suffix)
            };
        }
    }
    raw
}

/// Conversa da sessão ativa.
pub fn conversation(app: &Playground, window: &Window, cx: &mut Context<Playground>) -> Div {
    let cols = crate::ui::shell::columns(app);
    let (column_max_w, bubble_max_w) = conversation_widths(cols.center);
    let pad_x = if cols.center < 640.0 { 14.0 } else { 20.0 };
    let has_conversation = app.active_session.is_some()
        && (!app.messages.is_empty()
            || !app.live_text.is_empty()
            || !app.tool_events.is_empty()
            || app.sending);
    let p = palette();
    let view = active_view();

    let mut frame = div()
        .relative()
        .flex()
        .flex_col()
        .size_full()
        .min_w_0()
        .bg(p.bg_base)
        .child(header(app, cx));

    if view == ConversationView::Trajectory {
        return frame
            .child(trajectory_view(app, column_max_w, pad_x, cx))
            .child(composer_bar(app, window, column_max_w, pad_x, cx));
    }

    if has_conversation {
        let (transcript_el, show_jump_to_bottom) =
            transcript(app, column_max_w, bubble_max_w, pad_x, cx);
        frame = frame.child(transcript_el);
        if show_jump_to_bottom {
            frame = frame.child(jump_to_bottom_button(cx));
        }
        frame = frame.children(app.pending_approval.as_ref().map(|approval| {
            div()
                .w_full()
                .flex()
                .justify_center()
                .px(px(pad_x))
                .pb(px(10.))
                .child(
                    div()
                        .w_full()
                        .max_w(px(column_max_w))
                        .child(approval_card(approval, cx)),
                )
        }));
        if let Some(questions) = app.questions.as_ref().filter(|items| !items.is_empty()) {
            frame = frame.child(
                div()
                    .w_full()
                    .flex()
                    .justify_center()
                    .px(px(pad_x))
                    .pb(px(10.))
                    .child(
                        div()
                            .w_full()
                            .max_w(px(column_max_w))
                            .child(inline_questions_card(questions, cx)),
                    ),
            );
        }
        frame.child(composer_bar(app, window, column_max_w, pad_x, cx))
    } else {
        frame.child(
            empty_hero(app, window, column_max_w, pad_x, cx)
                .flex_1()
                .min_h_0(),
        )
    }
}

/// Header da conversa (spec §3): 76px, borda inferior hairline (`border_l3`),
/// botão da sidebar apenas quando recolhida/drawer, título da sessão, status,
/// toggle do painel direito e alternador Conversa | Trajetória.
fn header(app: &Playground, cx: &mut Context<Playground>) -> Div {
    let p = palette();
    let active_meta = app
        .active_session
        .as_ref()
        .and_then(|id| app.sessions.iter().find(|session| &session.id == id));
    let title = active_meta
        .map(|session| session.title.clone())
        .unwrap_or_else(|| {
            app.active_session
                .clone()
                .unwrap_or_else(|| "Nova conversa".to_string())
        });
    let model_hint = app
        .selected_model
        .as_deref()
        .or_else(|| active_meta.map(|session| session.model.as_str()))
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(|value| value.rsplit('/').next().unwrap_or(value).to_string());
    let streaming = app.sending || !app.live_text.is_empty();
    let show_sidebar_btn = app.layout.is_collapsed() || app.layout.is_narrow();
    let view = active_view();

    let mut top_row = div().flex().items_center().gap(px(10.)).pb(px(8.));
    if show_sidebar_btn {
        top_row = top_row.child(crate::ui::shell::sidebar_toggle_button(app, cx));
    }
    top_row = top_row
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .items_baseline()
                .gap(px(10.))
                .child(
                    div()
                        .truncate()
                        .text_size(px(20.))
                        .line_height(px(26.))
                        .font_weight(gpui::FontWeight::MEDIUM)
                        .text_color(p.label_primary)
                        .child(title),
                )
                .when_some(model_hint, |this, hint| {
                    this.child(
                        div()
                            .truncate()
                            .text_size(px(12.))
                            .line_height(px(18.))
                            .text_color(p.label_caption)
                            .child(hint),
                    )
                }),
        )
        .child(status_chip(
            streaming,
            app.elapsed_turn_ms(),
            app.last_turn_stats.as_ref().map(|s| s.duration_ms),
        ))
        .child(rightbar_toggle(app, cx));

    let tabs = div()
        .flex()
        .items_center()
        .gap(px(8.))
        .child(view_tab(
            "conversation-view-chat",
            IconKind::Chat,
            "Conversa",
            view == ConversationView::Chat,
            cx.listener(|_app, _event, _window, cx| {
                set_active_view(ConversationView::Chat);
                cx.notify();
            }),
        ))
        .child(view_tab(
            "conversation-view-trajectory",
            IconKind::Branch,
            "Trajetória",
            view == ConversationView::Trajectory,
            cx.listener(|_app, _event, _window, cx| {
                set_active_view(ConversationView::Trajectory);
                cx.notify();
            }),
        ));

    div()
        .min_h(px(84.))
        .flex()
        .flex_col()
        .justify_between()
        .pt(px(14.))
        .pl(px(22.))
        .pr(px(24.))
        .border_b_1()
        .border_color(p.border_l2)
        .child(top_row)
        .child(tabs)
}

fn view_tab(
    id: &'static str,
    icon_kind: IconKind,
    label: &'static str,
    active: bool,
    on_click: impl Fn(&gpui::ClickEvent, &mut Window, &mut gpui::App) + 'static,
) -> gpui::Stateful<Div> {
    let p = palette();
    let fg = if active {
        p.label_primary
    } else {
        p.label_tertiary
    };
    div()
        .id(id)
        .relative()
        .cursor_pointer()
        .flex()
        .items_center()
        .gap(px(8.))
        .h(px(32.))
        .px(px(10.))
        .rounded_t(px(radius::SM))
        .text_size(px(13.5))
        .line_height(px(18.))
        .font_weight(gpui::FontWeight::MEDIUM)
        .text_color(fg)
        .hover(|style| {
            style
                .bg(palette().interactive_bg_hover)
                .text_color(palette().label_primary)
        })
        .active(|style| style.bg(palette().interactive_bg_active))
        .on_click(on_click)
        .child(icons::icon(icon_kind, 14., fg))
        .child(label)
        .when(active, |this| {
            this.child(
                div()
                    .absolute()
                    .bottom_0()
                    .left_0()
                    .right_0()
                    .h(px(2.))
                    .rounded_full()
                    .bg(p.brand_primary)
                    .shadow(shadow_cream_glow()),
            )
        })
}

/// Pílula delineada de estado no header: "Trabalhando · 56,0s" ou "Pronta · 2,4s".
fn status_chip(streaming: bool, elapsed_ms: Option<u64>, last_duration_ms: Option<u64>) -> Div {
    let p = palette();
    let label = if streaming {
        match elapsed_ms {
            Some(ms) => format!("Trabalhando · {}", format_elapsed_s(ms)),
            None => "Trabalhando…".to_string(),
        }
    } else if let Some(ms) = last_duration_ms.filter(|ms| *ms > 0) {
        format!("Pronta · {}", format_elapsed_s(ms))
    } else {
        "Pronta".to_string()
    };
    div()
        .flex()
        .items_center()
        .gap(px(8.))
        .h(px(32.))
        .px(px(12.))
        .rounded_full()
        .bg(p.specific_selector)
        .border_1()
        .border_color(p.border_l3)
        .child(icons::equalizer_bars(
            "header-eq",
            if streaming {
                p.brand_primary
            } else {
                p.label_tertiary
            },
            streaming,
            14.0,
        ))
        .child(
            div()
                .font_family("monospace")
                .text_size(px(12.))
                .line_height(px(16.))
                .font_weight(gpui::FontWeight::MEDIUM)
                .text_color(if streaming {
                    p.label_primary
                } else {
                    p.label_secondary
                })
                .child(label),
        )
}

/// Botão de ação do header que abre/fecha o painel direito.
fn rightbar_toggle(app: &Playground, cx: &mut Context<Playground>) -> gpui::Stateful<Div> {
    let p = palette();
    let shown = app.layout.rightbar_shown;
    let has_attention = app.pending_approval.is_some()
        || app
            .approvals
            .as_ref()
            .is_some_and(|items| !items.is_empty())
        || app
            .questions
            .as_ref()
            .is_some_and(|items| !items.is_empty());

    div()
        .id("conversation-toggle-rightbar")
        .cursor_pointer()
        .flex()
        .items_center()
        .gap(px(8.))
        .h(px(32.))
        .px(px(14.))
        .rounded_full()
        .border_1()
        .border_color(if shown { p.border_l4 } else { p.border_l3 })
        .bg(if shown {
            p.bg_layer_2
        } else {
            p.specific_selector
        })
        .text_size(px(13.))
        .line_height(px(18.))
        .font_weight(gpui::FontWeight::MEDIUM)
        .text_color(p.label_primary)
        .hover(|style| style.bg(palette().interactive_bg_hover))
        .active(|style| style.bg(palette().interactive_bg_active))
        .on_click(cx.listener(|app, _event, _window, cx| {
            if app.layout.rightbar_shown {
                app.layout.close_rightbar();
            } else {
                app.layout.open_rightbar(RightbarMode::Normal);
            }
            cx.notify();
        }))
        .child(
            div()
                .size(px(7.))
                .rounded_full()
                .bg(if has_attention {
                    p.approval_amber
                } else {
                    p.brand_primary
                })
                .shadow(shadow_cream_glow()),
        )
        .child("Painel")
}

/// Botão flutuante para retornar ao fim do transcript quando o usuário rolou para cima.
fn jump_to_bottom_button(cx: &mut Context<Playground>) -> Div {
    let p = palette();
    div().w_full().flex().justify_center().pb(px(6.)).child(
        div()
            .id("conversation-jump-bottom")
            .cursor_pointer()
            .flex()
            .items_center()
            .gap(px(6.))
            .h(px(28.))
            .px(px(12.))
            .rounded_full()
            .bg(p.surface_floating)
            .border_1()
            .border_color(p.border_l3)
            .shadow(crate::ui::motion::shadow_popover())
            .text_size(px(12.))
            .font_weight(gpui::FontWeight::MEDIUM)
            .text_color(p.label_secondary)
            .hover(|style| {
                style
                    .bg(palette().interactive_bg_hover)
                    .text_color(palette().label_primary)
            })
            .active(|style| style.bg(palette().interactive_bg_active))
            .on_click(cx.listener(|_app, _event, _window, cx| {
                scroll_to_bottom();
                cx.notify();
            }))
            .child(icons::icon(IconKind::ArrowDown, 13., p.label_secondary))
            .child("Ir para o fim"),
    )
}

/// Transcript rolável: conteúdo com largura responsiva centralizada e follow do fim.
fn transcript(
    app: &Playground,
    column_max_w: f32,
    bubble_max_w: f32,
    pad_x: f32,
    cx: &mut Context<Playground>,
) -> (gpui::Stateful<Div>, bool) {
    let session = app.active_session.clone().unwrap_or_default();
    let messages: Vec<HostMessage> = app.messages.clone();
    let live_text = app.live_text.clone();
    let sending = app.sending;
    let streaming = sending || !live_text.is_empty();
    let verbose = app.layout.verbose_timeline;

    let (handle, show_jump_to_bottom) = with_transcript_scroll(|state| {
        let max_offset = state.handle.max_offset().height;
        let current_y = state.handle.offset().y;
        let at_bottom = (current_y + max_offset).abs() <= px(16.);
        if at_bottom {
            state.following = true;
        } else if !streaming && max_offset > px(40.) {
            state.following = false;
        }
        if state.following && streaming {
            state.handle.scroll_to_bottom();
        }
        let scrolled_up = !state.following && max_offset > px(80.);
        (state.handle.clone(), scrolled_up)
    })
    .unwrap_or_default();

    let mut content = div().flex().flex_col().items_start().w_full();
    let mut previous_role: Option<&str> = None;

    for (index, message) in messages.iter().enumerate() {
        let gap = turn_gap(previous_role, message.role.as_str());
        let row: gpui::AnyElement = match message.role.as_str() {
            "user" => user_bubble(&session, index, &message.text, bubble_max_w, cx),
            "tool" => message_tool_row(&session, index, &message.text, cx).into_any_element(),
            _ => assistant_block(
                &session,
                index,
                &message.text,
                verbose,
                app.turn_stats.get(&index),
                cx,
            ),
        };
        content = content.child(div().w_full().mt(px(gap)).child(row));
        previous_role = Some(message.role.as_str());
    }

    // Eventos de tool call capturados do stream SSE (antes da resposta ao vivo).
    if !app.tool_events.is_empty() {
        let gap = turn_gap(previous_role, "tool");
        let base_index = messages.len();
        let group_key = format!("{}::tool-group::{}", session, base_index);
        let default_open = sending || verbose || app.tool_events.len() <= 6;
        let expanded = if is_tool_expanded(&group_key) {
            !default_open
        } else {
            default_open
        };
        let toggle_key = group_key.clone();
        let p = palette();
        let count = app.tool_events.len();
        let count_label = if count == 1 {
            "Atividade do turno (1 chamada)".to_string()
        } else {
            format!("Atividade do turno ({} chamadas)", count)
        };
        let mut group = div().flex().flex_col().w_full().min_w_0().gap(px(8.));
        group = group.child(
            div()
                .id(ElementId::from(SharedString::from(format!(
                    "conversation-tool-group-{}",
                    base_index
                ))))
                .cursor_pointer()
                .flex()
                .items_center()
                .gap(px(8.))
                .h(px(28.))
                .px(px(4.))
                .rounded(px(radius::SM))
                .hover(|style| style.bg(palette().interactive_bg_hover))
                .active(|style| style.bg(palette().interactive_bg_active))
                .on_click(cx.listener(move |_app, _event, _window, cx| {
                    toggle_tool_expanded(&toggle_key);
                    cx.notify();
                }))
                .child(icons::icon(
                    if expanded {
                        IconKind::ChevronDown
                    } else {
                        IconKind::ChevronRight
                    },
                    12.,
                    p.label_tertiary,
                ))
                .child(
                    div()
                        .text_size(px(13.))
                        .font_weight(gpui::FontWeight::MEDIUM)
                        .text_color(p.label_primary)
                        .child(count_label),
                ),
        );
        if expanded {
            let mut inner = div()
                .flex()
                .flex_col()
                .gap(px(4.))
                .w_full()
                .rounded(px(radius::MD))
                .bg(p.bg_layer_1)
                .border_1()
                .border_color(p.border_l2)
                .px(px(14.))
                .py(px(10.));
            for (offset, event) in app.tool_events.iter().enumerate() {
                inner = inner.child(event_tool_row(&session, base_index + offset, event, cx));
            }
            group = group.child(inner);
        }
        content = content.child(div().w_full().mt(px(gap)).child(group));
        previous_role = Some("tool");
    }

    // Texto ao vivo do streaming, no fluxo do turno atual.
    if !live_text.is_empty() || sending {
        let gap = turn_gap(previous_role, "assistant");
        let active_tool = app
            .tool_events
            .last()
            .filter(|ev| ev.kind.contains("call"))
            .map(|ev| tool_event_parts(ev).0);
        let elapsed_ms = app.elapsed_turn_ms();
        let ttft_ms = app.turn_started_at.and_then(|started| {
            app.turn_first_token_at
                .map(|first| first.saturating_duration_since(started).as_millis() as u64)
        });
        content = content.child(
            live_row(
                &session,
                messages.len(),
                &live_text,
                sending,
                verbose,
                elapsed_ms,
                ttft_ms,
                active_tool.as_deref(),
                cx,
            )
            .mt(px(gap)),
        );
    }

    let scroll = div()
        .id("conversation-transcript")
        .flex_1()
        .min_h_0()
        .min_w_0()
        .overflow_y_scroll()
        .track_scroll(&handle)
        .flex()
        .flex_col()
        .items_center()
        .py(px(16.))
        .px(px(pad_x))
        .child(
            div()
                .w_full()
                .max_w(px(column_max_w))
                .flex()
                .flex_col()
                .items_start()
                .child(content),
        );

    (scroll, show_jump_to_bottom)
}

/// Botão discreto de copiar mensagem revelado ao passar o mouse no grupo.
fn copy_action(
    element_id: SharedString,
    group_name: SharedString,
    text: String,
    cx: &mut Context<Playground>,
) -> gpui::Stateful<Div> {
    let p = palette();
    div()
        .id(element_id)
        .cursor_pointer()
        .flex()
        .items_center()
        .h(px(22.))
        .px(px(8.))
        .rounded(px(6.))
        .bg(p.bg_layer_1)
        .border_1()
        .border_color(p.border_l2)
        .text_size(px(11.))
        .text_color(p.label_caption)
        .opacity(0.)
        .group_hover(group_name, |style| style.opacity(1.))
        .hover(|style| {
            style
                .bg(palette().interactive_bg_hover)
                .text_color(palette().label_primary)
        })
        .active(|style| style.bg(palette().interactive_bg_active))
        .on_click(cx.listener(move |app, _event, _window, cx| {
            cx.write_to_clipboard(ClipboardItem::new_string(text.clone()));
            app.notify_toast("Mensagem copiada.", cx);
        }))
        .child("Copiar")
}

/// Bolha da mensagem do usuário: alinhada à direita, cápsula delineada com ícone.
fn user_bubble(
    session: &str,
    index: usize,
    text: &str,
    bubble_max_w: f32,
    cx: &mut Context<Playground>,
) -> gpui::AnyElement {
    let p = palette();
    let group_name: SharedString = format!("user-msg-{}-{}", session, index).into();
    let copy_id: SharedString = format!("copy-user-msg-{}-{}", session, index).into();
    let anim_id: SharedString = format!("anim-user-msg-{}-{}", session, index).into();

    div()
        .group(group_name.clone())
        .flex()
        .flex_col()
        .items_end()
        .w_full()
        .gap(px(4.))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(10.))
                .max_w(px(bubble_max_w))
                .min_w_0()
                .rounded(px(16.))
                .px(px(16.))
                .py(px(11.))
                .bg(p.specific_bubble)
                .border_1()
                .border_color(p.border_l3)
                .text_size(px(14.))
                .line_height(px(22.))
                .text_color(p.label_primary)
                .child(icons::icon(IconKind::InfoHex, 15., p.label_secondary))
                .child(div().flex_1().min_w_0().child(text.to_string())),
        )
        .child(copy_action(copy_id, group_name, text.to_string(), cx))
        .with_animation(
            anim_id,
            Animation::new(DURATION_NORMAL).with_easing(ease_out_emil),
            |element, delta| element.mt(px(4.0 * (1.0 - delta))).opacity(delta),
        )
        .into_any_element()
}

/// Bloco do assistente: sem bolha, largura total, Markdown nativo, telemetria de
/// turno e botão de cópia discreto.
fn assistant_block(
    session: &str,
    index: usize,
    text: &str,
    verbose: bool,
    stats: Option<&TurnStats>,
    cx: &mut Context<Playground>,
) -> gpui::AnyElement {
    let p = palette();
    let group_name: SharedString = format!("assistant-msg-{}-{}", session, index).into();
    let copy_id: SharedString = format!("copy-assistant-msg-{}-{}", session, index).into();
    let anim_id: SharedString = format!("anim-assistant-msg-{}-{}", session, index).into();
    let scope_key = format!("msg-{}-{}", session, index);

    let footer = div()
        .flex()
        .items_center()
        .justify_between()
        .gap(px(8.))
        .pt(px(2.))
        .child(if let Some(stats) = stats {
            div()
                .font_family("monospace")
                .text_size(px(11.))
                .text_color(p.label_caption)
                .child(format_turn_stats(stats))
        } else {
            div()
        })
        .child(copy_action(
            copy_id,
            group_name.clone(),
            text.to_string(),
            cx,
        ));

    div()
        .group(group_name)
        .flex()
        .flex_col()
        .w_full()
        .min_w_0()
        .gap(px(6.))
        .child(crate::ui::markdown::render(
            &scope_key, text, false, verbose, cx,
        ))
        .child(footer)
        .with_animation(
            anim_id,
            Animation::new(DURATION_NORMAL).with_easing(ease_out_emil),
            |element, delta| element.opacity(delta),
        )
        .into_any_element()
}

/// Texto ao vivo do streaming com barra autoral de trabalho, Markdown incremental
/// e cursor pulsante enquanto gera tokens.
#[allow(clippy::too_many_arguments)]
fn live_row(
    session: &str,
    index: usize,
    live_text: &str,
    sending: bool,
    verbose: bool,
    elapsed_ms: Option<u64>,
    ttft_ms: Option<u64>,
    active_tool: Option<&str>,
    cx: &mut Context<Playground>,
) -> Div {
    let p = palette();
    let scope_key = format!("live-{}-{}", session, index);
    let tokens = estimate_tokens(live_text);

    let state_label = if let Some(tool) = active_tool {
        format!("Executando {}", tool)
    } else if live_text.is_empty() {
        "Pensando".to_string()
    } else {
        "Respondendo".to_string()
    };

    let mut telemetry_parts = Vec::new();
    if let Some(ms) = elapsed_ms {
        telemetry_parts.push(format_elapsed_s(ms));
        if tokens > 0 {
            let mut line = format!("~{} tok", tokens);
            if ms >= 250 {
                let tps = (tokens as f64 / (ms as f64 / 1000.0)).round() as usize;
                if tps > 0 {
                    line.push_str(&format!(" · {} tok/s", tps));
                }
            }
            telemetry_parts.push(line);
        }
    }
    if let Some(ttft) = ttft_ms {
        telemetry_parts.push(format!("TTFT {}", format_elapsed_s(ttft)));
    }

    let status_bar = div()
        .flex()
        .items_center()
        .justify_between()
        .gap(px(16.))
        .min_h(px(42.))
        .px(px(14.))
        .py(px(9.))
        .rounded(px(radius::MD))
        .bg(p.bg_layer_1)
        .border_1()
        .border_color(p.border_l3)
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(10.))
                .child(icons::radial_dot_spinner("live-spinner", p.brand_primary))
                .child(
                    div()
                        .text_size(px(13.5))
                        .font_weight(gpui::FontWeight::MEDIUM)
                        .text_color(p.label_primary)
                        .child(state_label),
                ),
        )
        .child(icons::slanted_progress_bar(
            "live-slanted-bar",
            p.brand_primary,
            p.border_l3,
            12,
        ))
        .when(!telemetry_parts.is_empty(), |this| {
            this.child(
                div()
                    .font_family("monospace")
                    .text_size(px(12.))
                    .text_color(p.label_secondary)
                    .child(telemetry_parts.join(" · ")),
            )
        });

    if live_text.is_empty() {
        return div().flex().flex_col().w_full().min_w_0().child(status_bar);
    }

    div()
        .flex()
        .flex_col()
        .w_full()
        .min_w_0()
        .gap(px(12.))
        .child(status_bar)
        .child(
            div()
                .w_full()
                .min_w_0()
                .border_l_2()
                .border_color(p.brand_primary)
                .pl(px(12.))
                .child(crate::ui::markdown::render(
                    &scope_key, live_text, sending, verbose, cx,
                )),
        )
        .when(sending, |this| {
            this.child(
                div()
                    .pl(px(14.))
                    .child(icons::pulsing_squares("live-squares", p.brand_primary)),
            )
        })
}

/// Row de tool para uma mensagem `role == "tool"` do histórico.
fn message_tool_row(session: &str, index: usize, text: &str, cx: &mut Context<Playground>) -> Div {
    let name = tool_name(text).unwrap_or_else(|| "Ferramenta".to_string());
    tool_row(
        &format!("conversation-tool-{}-{}", session, index),
        tool_key(session, index),
        &name,
        &tool_summary(text),
        palette().label_tertiary,
        Some(text.to_string()),
        None,
        cx,
    )
}

/// Row de tool para um evento do stream SSE, com corpo IN (dados do evento).
fn event_tool_row(
    session: &str,
    index: usize,
    event: &HostEvent,
    cx: &mut Context<Playground>,
) -> Div {
    let (title, summary) = tool_event_parts(event);
    let body = serde_json::to_string_pretty(&event.data).unwrap_or_default();
    tool_row(
        &format!("conversation-event-{}-{}", session, index),
        tool_key(session, index),
        &title,
        &summary,
        tool_event_dot_color(&event.kind),
        None,
        Some(body),
        cx,
    )
}

/// Row de tool call tabular: ponto de estado + ícone vetorial + nome em coluna fixa + resumo JSON.
#[allow(clippy::too_many_arguments)]
fn tool_row(
    element_id: &str,
    key: String,
    title: &str,
    summary: &str,
    dot: gpui::Rgba,
    out_body: Option<String>,
    in_body: Option<String>,
    cx: &mut Context<Playground>,
) -> Div {
    let p = palette();
    let expanded = is_tool_expanded(&key);
    let toggle_key = key.clone();

    let mut card = div().flex().flex_col().w_full().min_w_0().gap(px(4.));
    let header = div()
        .id(ElementId::from(SharedString::from(element_id.to_string())))
        .cursor_pointer()
        .flex()
        .items_center()
        .gap(px(10.))
        .h(px(28.))
        .px(px(6.))
        .rounded(px(radius::SM))
        .min_w_0()
        .hover(|style| style.bg(palette().interactive_bg_hover))
        .active(|style| style.bg(palette().interactive_bg_active))
        .on_click(cx.listener(move |_app, _event, _window, cx| {
            toggle_tool_expanded(&toggle_key);
            cx.notify();
        }))
        .child(div().size(px(4.5)).rounded_full().flex_shrink_0().bg(dot))
        .child(icons::icon(tool_icon_kind(title), 15., p.label_secondary))
        .child(
            div()
                .w(px(145.))
                .flex_shrink_0()
                .truncate()
                .font_family("monospace")
                .text_size(px(13.))
                .line_height(px(20.))
                .font_weight(gpui::FontWeight::MEDIUM)
                .text_color(p.label_primary)
                .child(title.to_string()),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .font_family("monospace")
                .text_size(px(12.5))
                .line_height(px(20.))
                .text_color(p.label_tertiary)
                .child(summary.to_string()),
        );
    card = card.child(header);

    if expanded {
        let io_section = |label: &'static str, body: &str| {
            div()
                .flex()
                .gap(px(10.))
                .min_w_0()
                .child(
                    div()
                        .w(px(32.))
                        .flex_shrink_0()
                        .font_family("monospace")
                        .text_size(px(11.))
                        .line_height(px(16.))
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_color(p.label_caption)
                        .child(label),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .font_family("monospace")
                        .text_size(px(12.))
                        .line_height(px(18.))
                        .text_color(p.label_secondary)
                        .child(body.to_string()),
                )
        };
        let mut body = div()
            .id(ElementId::from(SharedString::from(format!(
                "conversation-tool-body-{}",
                key
            ))))
            .flex()
            .flex_col()
            .gap(px(8.))
            .w_full()
            .rounded(px(radius::LG))
            .border_1()
            .border_color(p.border_l1)
            .p(px(12.))
            .bg(p.markdown_code_block)
            .max_h(px(260.))
            .overflow_y_scroll();
        if let Some(input) = in_body {
            body = body.child(io_section("IN", &input));
        }
        if let Some(output) = out_body {
            body = body.child(io_section("OUT", &output));
        }
        let body_anim_id: SharedString = format!("conversation-tool-anim-{}", key).into();
        card = card.child(body.with_animation(
            body_anim_id,
            Animation::new(DURATION_FAST).with_easing(ease_out_emil),
            |element, delta| element.opacity(delta),
        ));
    }

    card
}

/// Cartão de aprovação (spec §3): raio 20px, borda 1px amber, strip de aviso
/// `10px 16px`, corpo com tool/argumentos e action row `14px 16px` gap 8px.
fn approval_card(approval: &HostApproval, cx: &mut Context<Playground>) -> Div {
    let p = palette();
    let tool = if approval.tool.trim().is_empty() {
        "Tool sem nome".to_string()
    } else {
        approval.tool.clone()
    };

    div()
        .flex()
        .flex_col()
        .rounded(px(radius::XL))
        .border_1()
        .border_color(p.approval_amber)
        .bg(p.card_fill)
        .overflow_hidden()
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .px(px(16.))
                .py(px(10.))
                .bg(p.approval_amber_wash)
                .child(
                    div()
                        .text_size(px(13.))
                        .line_height(px(20.))
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_color(p.approval_amber)
                        .child("Aprovação necessária"),
                ),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(8.))
                .px(px(16.))
                .py(px(12.))
                .child(
                    div()
                        .text_size(px(14.))
                        .line_height(px(22.))
                        .text_color(p.label_primary)
                        .child(format!("O agente quer usar a ferramenta {}.", tool)),
                )
                .when(!approval.arguments.trim().is_empty(), |this| {
                    this.child(
                        div()
                            .id("conversation-approval-args")
                            .rounded(px(radius::MD))
                            .p(px(10.))
                            .bg(p.markdown_code_block)
                            .border_1()
                            .border_color(p.border_l1)
                            .max_h(px(160.))
                            .overflow_y_scroll()
                            .font_family("monospace")
                            .text_size(px(12.))
                            .line_height(px(18.))
                            .text_color(p.label_secondary)
                            .child(approval.arguments.clone()),
                    )
                }),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .px(px(16.))
                .py(px(14.))
                .child(action_button(
                    "conversation-approve",
                    "Aprovar",
                    true,
                    cx.listener(|app, _event, _window, cx| {
                        app.resolve_approval(true, cx);
                    }),
                ))
                .child(action_button(
                    "conversation-reject",
                    "Recusar",
                    false,
                    cx.listener(|app, _event, _window, cx| {
                        app.resolve_approval(false, cx);
                    }),
                )),
        )
}

/// Cartão inline compacto de perguntas pendentes do agente (`ask_user_question`).
fn inline_questions_card(questions: &[QuestionSet], cx: &mut Context<Playground>) -> Div {
    let p = palette();
    let count = questions.len();
    let first = &questions[0];
    let first_question = first.questions.first();
    let set_id = first.id.clone();

    let mut card = div()
        .flex()
        .flex_col()
        .gap(px(10.))
        .rounded(px(radius::XL))
        .border_1()
        .border_color(p.state_business_primary)
        .bg(p.card_fill)
        .px(px(16.))
        .py(px(12.))
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap(px(8.))
                .child(
                    div()
                        .text_size(px(13.))
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_color(p.state_business_primary)
                        .child(if count == 1 {
                            "Pergunta do agente".to_string()
                        } else {
                            format!("{} conjuntos de perguntas aguardando", count)
                        }),
                )
                .child(
                    div()
                        .id("conversation-open-questions-dock")
                        .cursor_pointer()
                        .px(px(10.))
                        .py(px(4.))
                        .rounded(px(radius::SM))
                        .bg(p.specific_selector)
                        .text_size(px(12.))
                        .text_color(p.label_primary)
                        .hover(|style| style.bg(palette().interactive_bg_hover))
                        .on_click(cx.listener(|app, _event, _window, cx| {
                            app.rightbar_tab = RightbarTab::Approvals;
                            app.layout.open_rightbar(RightbarMode::Normal);
                            cx.notify();
                        }))
                        .child("Abrir no painel"),
                ),
        );

    if let Some(q) = first_question {
        let q_id = q.id.clone();
        let multi = q.multi_select;
        let opts = div()
            .flex()
            .flex_wrap()
            .gap(px(6.))
            .children(q.options.iter().enumerate().map(|(idx, opt)| {
                let s_id = set_id.clone();
                let q_id_inner = q_id.clone();
                let opt_label = opt.clone();
                div()
                    .id(SharedString::from(format!(
                        "inline-q-opt-{}-{}",
                        set_id, idx
                    )))
                    .cursor_pointer()
                    .px(px(10.))
                    .py(px(5.))
                    .rounded(px(radius::SM))
                    .bg(p.bg_layer_2)
                    .border_1()
                    .border_color(p.border_l2)
                    .text_size(px(12.))
                    .text_color(p.label_primary)
                    .hover(|style| style.bg(palette().interactive_bg_hover))
                    .on_click(cx.listener(move |app, _event, _window, cx| {
                        app.toggle_question_option(&s_id, &q_id_inner, &opt_label, multi, cx);
                        if !multi {
                            app.submit_question_answer(&s_id, cx);
                        }
                    }))
                    .child(opt.clone())
            }));
        card = card
            .child(
                div()
                    .text_size(px(13.))
                    .text_color(p.label_primary)
                    .child(q.question.clone()),
            )
            .child(opts);
    }

    card
}

/// Botão da action row do cartão de aprovação: primário (brand) ou ghost com hover vermelho.
fn action_button(
    id: &'static str,
    label: &'static str,
    primary: bool,
    on_click: impl Fn(&gpui::ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static,
) -> gpui::Stateful<Div> {
    let p = palette();
    let base = div()
        .id(id)
        .cursor_pointer()
        .flex()
        .items_center()
        .h(px(36.))
        .px(px(14.))
        .rounded(px(radius::MD))
        .text_size(px(14.))
        .line_height(px(22.))
        .font_weight(gpui::FontWeight::MEDIUM)
        .active(|style| style.bg(palette().interactive_bg_active))
        .on_click(on_click);

    if primary {
        base.bg(p.brand_primary)
            .text_color(p.label_on_color)
            .hover(|style| style.bg(palette().brand_primary_hover))
            .child(label)
    } else {
        base.border_1()
            .border_color(p.border_l2)
            .text_color(p.label_secondary)
            .hover(|style| {
                let p = palette();
                style.bg(p.state_error_wash).text_color(p.state_error)
            })
            .child(label)
    }
}

/// Herói de estado vazio no padrão New Session do dsh: marca, chip do workspace,
/// compositor centralizado (`52px` min-height), chips de sugestão e atalhos.
fn empty_hero(
    app: &Playground,
    window: &Window,
    column_max_w: f32,
    pad_x: f32,
    cx: &mut Context<Playground>,
) -> Div {
    let p = palette();
    let (title, subtitle) = match app.active_session.as_deref() {
        None => (
            "Como posso ajudar hoje?",
            "Escreva abaixo para iniciar uma nova sessão ou escolha um ponto de partida.",
        ),
        Some(_) => (
            "Sessão pronta",
            "Envie sua primeira mensagem pelo compositor abaixo ou use / para comandos.",
        ),
    };

    let suggestions = [
        (
            "Explorar o projeto",
            "Resuma a arquitetura deste projeto e os arquivos principais.",
        ),
        (
            "Revisar alterações",
            "Analise as mudanças locais no git e aponte possíveis bugs.",
        ),
        (
            "Diagnosticar proxy",
            "Verifique o estado do proxy NVIDIA, modelos disponíveis e latência.",
        ),
    ];

    let workspace_chip = div()
        .id("hero-workspace-chip")
        .cursor_pointer()
        .flex()
        .items_center()
        .gap(px(6.))
        .h(px(26.))
        .px(px(10.))
        .rounded_full()
        .bg(p.bg_layer_1)
        .border_1()
        .border_color(p.border_l2)
        .text_size(px(12.))
        .text_color(p.label_secondary)
        .hover(|style| {
            style
                .bg(palette().interactive_bg_hover)
                .text_color(palette().label_primary)
        })
        .on_click(cx.listener(|app, _event, _window, cx| {
            app.rightbar_tab = RightbarTab::Files;
            app.layout.open_rightbar(RightbarMode::Normal);
            if !app.workspace_files_loaded && app.host_online {
                app.load_workspace_dir(None, cx);
            }
            cx.notify();
        }))
        .child(icons::icon(IconKind::Folder, 13., p.brand_primary))
        .child(workspace_display_path());

    let delays = [0.0_f32, 0.15, 0.28];
    let chips = div()
        .flex()
        .flex_wrap()
        .justify_center()
        .gap(px(8.))
        .children(
            suggestions
                .into_iter()
                .enumerate()
                .map(|(idx, (label, prompt))| {
                    let prompt_owned = prompt.to_string();
                    let delay = delays.get(idx).copied().unwrap_or(0.0);
                    div()
                        .id(SharedString::from(format!("hero-suggestion-{}", idx)))
                        .cursor_pointer()
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .h(px(32.))
                        .px(px(14.))
                        .rounded_full()
                        .bg(p.card_fill)
                        .border_1()
                        .border_color(p.border_l2)
                        .text_size(px(13.))
                        .font_weight(gpui::FontWeight::MEDIUM)
                        .text_color(p.label_secondary)
                        .hover(|style| {
                            let p = palette();
                            style
                                .bg(p.card_fill_hover)
                                .border_color(p.border_l3)
                                .text_color(p.label_primary)
                        })
                        .active(|style| style.bg(palette().interactive_bg_active))
                        .on_click(cx.listener(move |app, _event, window, cx| {
                            app.draft = prompt_owned.clone();
                            app.focus.focus(window);
                            cx.notify();
                        }))
                        .child(label)
                        .with_animation(
                            SharedString::from(format!("hero-chip-stagger-{}", idx)),
                            Animation::new(DURATION_NORMAL),
                            move |element, delta| {
                                let p = stagger_progress(delta, delay);
                                element.mt(px(6.0 * (1.0 - p))).opacity(p)
                            },
                        )
                }),
        );

    let shortcuts_hint = div()
        .flex()
        .flex_wrap()
        .justify_center()
        .gap(px(12.))
        .text_size(px(11.))
        .text_color(p.label_caption)
        .child("Enter enviar")
        .child("·")
        .child("/ comandos")
        .child("·")
        .child("@ arquivos")
        .child("·")
        .child("Ctrl+/ atalhos");

    div()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .px(px(pad_x))
        .pb(px(24.))
        .child(
            div()
                .w_full()
                .max_w(px(column_max_w))
                .flex()
                .flex_col()
                .items_center()
                .gap(px(14.))
                .child(workspace_chip)
                .child(
                    div()
                        .text_size(px(21.))
                        .line_height(px(30.))
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_color(p.label_primary)
                        .child(title),
                )
                .child(
                    div()
                        .max_w(px(480.))
                        .text_center()
                        .text_size(px(13.))
                        .line_height(px(20.))
                        .text_color(p.label_caption)
                        .child(subtitle),
                )
                .child(
                    div()
                        .w_full()
                        .pt(px(4.))
                        .child(crate::ui::composer::composer(app, window, true, cx)),
                )
                .child(chips)
                .child(shortcuts_hint),
        )
}

/// Faixa do compositor abaixo do transcript, centralizada na mesma coluna da conversa.
fn composer_bar(
    app: &Playground,
    window: &Window,
    column_max_w: f32,
    pad_x: f32,
    cx: &mut Context<Playground>,
) -> Div {
    div()
        .w_full()
        .flex()
        .justify_center()
        .px(px(pad_x))
        .pb(px(16.))
        .pt(px(4.))
        .child(
            div()
                .w_full()
                .max_w(px(column_max_w))
                .child(crate::ui::composer::composer(app, window, false, cx)),
        )
}

/// Visão alternativa da mesma conversa: ledger de eventos agrupado por turno.
fn trajectory_view(
    app: &Playground,
    column_max_w: f32,
    pad_x: f32,
    cx: &mut Context<Playground>,
) -> gpui::Stateful<Div> {
    let p = palette();
    let session = app.active_session.clone().unwrap_or_default();
    let total_msgs = app.messages.len();
    let total_tools =
        app.messages.iter().filter(|m| m.role == "tool").count() + app.tool_events.len();
    let total_chars: usize = app.messages.iter().map(|m| m.text.chars().count()).sum();

    // Agrupa mensagens em turnos iniciados por `role == "user"`.
    let mut turns: Vec<Vec<(usize, &HostMessage)>> = Vec::new();
    for (idx, msg) in app.messages.iter().enumerate() {
        if msg.role == "user" || turns.is_empty() {
            turns.push(vec![(idx, msg)]);
        } else if let Some(last) = turns.last_mut() {
            last.push((idx, msg));
        }
    }

    let summary = div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap(px(16.))
        .p(px(14.))
        .rounded(px(radius::XL))
        .bg(p.card_fill)
        .border_1()
        .border_color(p.border_l2)
        .child(traj_stat("Turnos", format!("{}", turns.len())))
        .child(traj_stat("Mensagens", format!("{}", total_msgs)))
        .child(traj_stat("Ferramentas", format!("{}", total_tools)))
        .child(traj_stat(
            "Caracteres",
            crate::ui::widgets::number(total_chars as i64),
        ));

    let mut list = div().flex().flex_col().gap(px(12.)).w_full();
    if turns.is_empty() && app.tool_events.is_empty() {
        list = list.child(
            div()
                .p(px(16.))
                .rounded(px(radius::XL))
                .bg(p.card_fill)
                .border_1()
                .border_color(p.border_l1)
                .text_sm()
                .text_color(p.label_caption)
                .child("Nenhum evento registrado nesta sessão ainda."),
        );
    } else {
        for (turn_idx, items) in turns.into_iter().enumerate() {
            let mut turn_card = div()
                .flex()
                .flex_col()
                .gap(px(8.))
                .p(px(14.))
                .rounded(px(radius::XL))
                .bg(p.card_fill)
                .border_1()
                .border_color(p.border_l2)
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(
                            div()
                                .text_xs()
                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                .text_color(p.label_secondary)
                                .child(format!("Turno {}", turn_idx + 1)),
                        )
                        .child(
                            div()
                                .text_xs()
                                .text_color(p.label_caption)
                                .child(format!("{} eventos", items.len())),
                        ),
                );
            for (msg_idx, msg) in items {
                let key = format!("traj::{}::{}", session, msg_idx);
                let expanded = is_tool_expanded(&key);
                let toggle_key = key.clone();
                let preview = tool_summary(&msg.text);
                let mut row = div()
                    .flex()
                    .flex_col()
                    .gap(px(6.))
                    .p(px(8.))
                    .rounded(px(radius::MD))
                    .bg(p.bg_layer_1)
                    .border_1()
                    .border_color(p.border_l1)
                    .child(
                        div()
                            .id(SharedString::from(format!("traj-row-{}", msg_idx)))
                            .cursor_pointer()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .on_click(cx.listener(move |_app, _event, _window, cx| {
                                toggle_tool_expanded(&toggle_key);
                                cx.notify();
                            }))
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(p.label_caption)
                                    .child(if expanded { "▾" } else { "▸" }),
                            )
                            .child(
                                div()
                                    .px(px(6.))
                                    .py(px(2.))
                                    .rounded(px(4.))
                                    .bg(p.specific_selector)
                                    .text_xs()
                                    .font_weight(gpui::FontWeight::MEDIUM)
                                    .text_color(p.label_primary)
                                    .child(role_label(&msg.role)),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .text_xs()
                                    .text_color(p.label_secondary)
                                    .child(preview),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(p.label_caption)
                                    .child(format!("{} chars", msg.text.chars().count())),
                            ),
                    );
                if expanded {
                    row = row.child(
                        div()
                            .p(px(10.))
                            .rounded(px(radius::SM))
                            .bg(p.markdown_code_block)
                            .font_family("monospace")
                            .text_xs()
                            .text_color(p.label_secondary)
                            .child(msg.text.clone()),
                    );
                }
                turn_card = turn_card.child(row);
            }
            list = list.child(turn_card);
        }
    }

    div()
        .id("conversation-trajectory-scroll")
        .flex_1()
        .min_h_0()
        .min_w_0()
        .overflow_y_scroll()
        .flex()
        .flex_col()
        .items_center()
        .py(px(16.))
        .px(px(pad_x))
        .child(
            div()
                .w_full()
                .max_w(px(column_max_w))
                .flex()
                .flex_col()
                .gap(px(14.))
                .child(summary)
                .child(list),
        )
}

fn traj_stat(label: &'static str, value: String) -> Div {
    let p = palette();
    div()
        .flex()
        .flex_col()
        .gap(px(2.))
        .min_w(px(90.))
        .child(div().text_xs().text_color(p.label_caption).child(label))
        .child(
            div()
                .text_size(px(16.))
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .text_color(p.label_primary)
                .child(value),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn conversation_widths_scale_responsively_without_collapsing() {
        let (col_narrow, bubble_narrow) = conversation_widths(400.0);
        assert_eq!(col_narrow, 372.0);
        assert!((bubble_narrow - 267.84).abs() < 0.01);

        let (col_wide, bubble_wide) = conversation_widths(1400.0);
        assert_eq!(col_wide, 1180.0);
        assert_eq!(bubble_wide, 740.0);
    }

    #[test]
    fn role_labels_cover_the_known_roles() {
        assert_eq!(role_label("user"), "Você");
        assert_eq!(role_label("assistant"), "Assistente");
        assert_eq!(role_label("tool"), "Ferramenta");
        assert_eq!(role_label("desconhecido"), "Mensagem");
    }

    #[test]
    fn tool_name_reads_the_json_contract() {
        assert_eq!(
            tool_name(r#"{"tool":"shell","arguments":{"cmd":"ls"}}"#),
            Some("shell".to_string())
        );
        assert_eq!(tool_name("texto solto"), None);
        assert_eq!(tool_name(r#"{"name":"read"}"#), Some("read".to_string()));
    }

    #[test]
    fn tool_summary_truncates_long_lines() {
        let long = "x".repeat(200);
        let summary = tool_summary(&long);
        assert_eq!(summary.chars().count(), 121);
        assert!(summary.ends_with('…'));
        assert_eq!(tool_summary(""), "Chamada sem detalhes");
    }

    #[test]
    fn tool_expansion_toggles_and_persists() {
        let key = "sessao-teste::0";
        assert!(!is_tool_expanded(key));
        assert!(toggle_tool_expanded(key));
        assert!(is_tool_expanded(key));
        assert!(!toggle_tool_expanded(key));
        assert!(!is_tool_expanded(key));
    }

    #[test]
    fn turn_gaps_follow_the_spec_scale() {
        assert_eq!(turn_gap(None, "user"), 0.0);
        assert_eq!(turn_gap(None, "assistant"), 0.0);
        assert_eq!(turn_gap(Some("user"), "assistant"), 12.0);
        assert_eq!(turn_gap(Some("assistant"), "user"), 44.0);
        assert_eq!(turn_gap(Some("tool"), "user"), 44.0);
        assert_eq!(turn_gap(Some("user"), "user"), 4.0);
        assert_eq!(turn_gap(Some("assistant"), "tool"), 4.0);
        assert_eq!(turn_gap(Some("tool"), "tool"), 4.0);
    }

    #[test]
    fn tool_event_parts_prefer_the_tool_field() {
        let event = HostEvent {
            id: 1,
            kind: "tool.call".to_string(),
            data: serde_json::json!({"tool": "shell", "args": {"cmd": "ls"}}),
        };
        let (title, summary) = tool_event_parts(&event);
        assert_eq!(title, "shell");
        assert!(summary.contains("tool.call") || summary.contains("shell"));
    }

    #[test]
    fn tool_event_dot_reflects_the_lifecycle() {
        assert_eq!(tool_event_dot("tool.call"), color::BUSINESS_PRIMARY);
        assert_eq!(tool_event_dot("tool.result"), color::STATE_SUCCESS);
        assert_eq!(tool_event_dot("tool.unknown"), color::LABEL_TERTIARY);
    }

    #[test]
    fn tool_icon_maps_known_categories() {
        assert_eq!(tool_icon("read_file"), "▤");
        assert_eq!(tool_icon("edit_file"), "✎");
        assert_eq!(tool_icon("bash"), "❯");
        assert_eq!(tool_icon("grep_search"), "⌕");
        assert_eq!(tool_icon("web_fetch"), "◎");
        assert_eq!(tool_icon("custom_tool"), "⚙");
    }

    #[test]
    fn tool_icon_kind_maps_known_categories() {
        assert_eq!(tool_icon_kind("list_directory"), IconKind::Folder);
        assert_eq!(tool_icon_kind("edit_file"), IconKind::Edit);
        assert_eq!(tool_icon_kind("run_command"), IconKind::Terminal);
        assert_eq!(tool_icon_kind("grep_search"), IconKind::Search);
        assert_eq!(tool_icon_kind("tool.result"), IconKind::Gear);
    }

    #[test]
    fn format_elapsed_and_turn_stats_display_telemetry() {
        assert_eq!(format_elapsed_s(840), "0,8s");
        assert_eq!(format_elapsed_s(2450), "2,5s");
        assert_eq!(format_elapsed_s(75_000), "1m 15s");

        let stats = TurnStats {
            duration_ms: 2000,
            ttft_ms: Some(500),
            output_tokens: 100,
            tool_calls: 2,
            model: "kimi-k3.1-pro".to_string(),
        };
        let line = format_turn_stats(&stats);
        assert!(line.contains("Concluído em 2,0s"));
        assert!(line.contains("TTFT 0,5s"));
        assert!(line.contains("~100 tok"));
        assert!(line.contains("50 tok/s"));
        assert!(line.contains("2 tools"));
    }
}
