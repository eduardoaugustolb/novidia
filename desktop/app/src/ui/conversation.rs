//! Conversa da sessão ativa no padrão Obsidian Monochrome:
//! - Estado vazio com gravura da marca, saudação personalizada e compositor ancorado;
//! - Header de 44px com breadcrumb `<projeto> / <sessão>`, alternador Conversa/Trajetória,
//!   status do turno e toggle do painel direito;
//! - Transcript com bolhas de usuário, Markdown nativo, cards de ferramentas em linguagem natural
//!   com resumo persistido por turno, barra de diff com botão `[Review]` e botão flutuante `↓`.

use std::cell::RefCell;

use gpui::prelude::*;
use gpui::{
    Animation, AnimationExt, ClipboardItem, Context, Div, ElementId, FontWeight, ObjectFit,
    ScrollWheelEvent, SharedString, StatefulInteractiveElement, Window, div, img, px,
};

use crate::api::models::{QuestionSet, ToolSummary, TurnDiff};
use crate::app::{Playground, RightbarTab, TurnStats, estimate_tokens};
use crate::host::{HostEvent, HostMessage};
#[cfg(test)]
use crate::theme::color;
use crate::theme::{brand_image_source, palette, radius};
use crate::ui::icons::{self, IconKind};
use crate::ui::layout::{HEADER_H, PAGE_PAD_X, RightbarMode};
use crate::ui::motion::{
    DURATION_FAST, DURATION_NORMAL, ease_out_emil, shadow_accent_glow, shadow_popover,
    stagger_progress,
};
use crate::ui::sidebar::format_relative_age;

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
pub fn conversation_widths(center_width: f32) -> (f32, f32) {
    let horizontal_pad = if center_width < 640.0 { 14.0 } else { 20.0 };
    let column_max_w = (center_width - horizontal_pad * 2.0).clamp(240.0, 1180.0);
    let user_bubble_max_w = (column_max_w * 0.72).clamp(220.0, 740.0);
    (column_max_w, user_bubble_max_w)
}

/// Espaçamento entre itens do transcript.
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

/// Compatibilidade com chamadas existentes em `app.rs`; a rolagem real usa `app.chat_scroll`.
pub fn scroll_to_bottom() {}

/// Compatibilidade com chamadas existentes em `app.rs`; a rolagem real usa `app.chat_scroll`.
pub fn scroll_if_following() {}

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

/// Nome amigável do usuário atual para a saudação da tela inicial.
pub fn display_user_name() -> String {
    let raw = std::env::var("USER")
        .or_else(|_| std::env::var("USERNAME"))
        .unwrap_or_default();
    let clean = raw.trim();
    if clean.is_empty() {
        return "Eduardo".to_string();
    }
    let first = clean.split(['.', '_', '-', ' ']).next().unwrap_or(clean);
    let mut chars = first.chars();
    match chars.next() {
        Some(c) => {
            let mut out = c.to_uppercase().to_string();
            out.push_str(chars.as_str());
            out
        }
        None => "Eduardo".to_string(),
    }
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

/// Ícone especializado por tipo de ferramenta.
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
        if let Some(name) = value.get(field).and_then(|value| value.as_str())
            && !name.trim().is_empty()
        {
            return Some(name.to_string());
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

#[cfg(test)]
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

/// Descrição em linguagem natural para uma chamada de ferramenta (nunca JSON bruto na linha resumo).
#[derive(Clone, Debug)]
struct FriendlyToolCall {
    raw_name: String,
    title: String,
    description: String,
    target: Option<String>,
    diff_stats: Option<(usize, usize)>,
    formatted_input: Option<String>,
    formatted_output: Option<String>,
    raw_json: String,
    status: ToolCallStatus,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum ToolCallStatus {
    Running,
    Success,
    Error,
}

fn friendly_title_for_tool(name: &str) -> String {
    let lower = name.trim().to_lowercase();
    if lower.contains("read") || lower.contains("view_file") {
        "Ler arquivo".to_string()
    } else if lower.contains("list") || lower.contains("dir") {
        "Listar diretório".to_string()
    } else if lower.contains("edit") || lower.contains("patch") || lower.contains("replace") {
        "Editar código".to_string()
    } else if lower.contains("write") || lower.contains("create_file") {
        "Escrever arquivo".to_string()
    } else if lower.contains("delete") || lower.contains("remove") {
        "Remover arquivo".to_string()
    } else if lower.contains("bash")
        || lower.contains("shell")
        || lower.contains("command")
        || lower.contains("exec")
        || lower.contains("run")
    {
        "Executar comando".to_string()
    } else if lower.contains("grep") || lower.contains("search") || lower.contains("glob") {
        "Buscar no código".to_string()
    } else if lower.contains("web") || lower.contains("fetch") || lower.contains("http") {
        "Consultar web".to_string()
    } else if lower.contains("plan") || lower.contains("todo") {
        "Atualizar plano".to_string()
    } else if name.trim().is_empty() {
        "Ferramenta".to_string()
    } else {
        name.trim().replace('_', " ")
    }
}

fn extract_target_from_value(val: &serde_json::Value) -> Option<String> {
    for key in [
        "path",
        "file_path",
        "file",
        "target",
        "dir",
        "directory",
        "command",
        "cmd",
        "pattern",
        "query",
        "url",
    ] {
        if let Some(s) = val.get(key).and_then(|v| v.as_str()) {
            let trimmed = s.trim();
            if !trimmed.is_empty() {
                let single_line = trimmed.lines().next().unwrap_or(trimmed);
                let mut out: String = single_line.chars().take(64).collect();
                if single_line.chars().count() > 64 {
                    out.push('…');
                }
                return Some(out);
            }
        }
    }
    None
}

fn format_human_json_fields(val: &serde_json::Value) -> String {
    if let Some(obj) = val.as_object() {
        let mut lines = Vec::new();
        for (k, v) in obj {
            let rendered = match v {
                serde_json::Value::String(s) => s.clone(),
                serde_json::Value::Bool(b) => b.to_string(),
                serde_json::Value::Number(n) => n.to_string(),
                serde_json::Value::Null => continue,
                other => serde_json::to_string_pretty(other).unwrap_or_default(),
            };
            if !rendered.trim().is_empty() {
                lines.push(format!("{}: {}", k, rendered));
            }
        }
        if !lines.is_empty() {
            return lines.join("\n");
        }
    }
    serde_json::to_string_pretty(val).unwrap_or_default()
}

fn build_friendly_from_block(
    name: &str,
    arguments: &serde_json::Value,
    summary: Option<&ToolSummary>,
    result_content: Option<&str>,
    is_error: bool,
) -> FriendlyToolCall {
    let title = summary
        .map(|s| s.human_title.clone())
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| friendly_title_for_tool(name));
    let target = summary
        .and_then(|s| s.target.clone())
        .filter(|s| !s.trim().is_empty())
        .or_else(|| extract_target_from_value(arguments));
    let description = summary
        .map(|s| s.human_description.clone())
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| match &target {
            Some(t) => t.clone(),
            None => title.clone(),
        });
    let diff_stats = summary.and_then(|s| s.diff_stats);
    let formatted_input = {
        let s = format_human_json_fields(arguments);
        if s.trim().is_empty() { None } else { Some(s) }
    };
    let formatted_output = result_content
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    let raw_json = serde_json::to_string_pretty(arguments).unwrap_or_default();
    let status = if is_error {
        ToolCallStatus::Error
    } else if result_content.is_some() {
        ToolCallStatus::Success
    } else {
        ToolCallStatus::Success
    };

    FriendlyToolCall {
        raw_name: name.to_string(),
        title,
        description,
        target,
        diff_stats,
        formatted_input,
        formatted_output,
        raw_json,
        status,
    }
}

fn build_friendly_from_event(event: &HostEvent) -> FriendlyToolCall {
    let raw_name = event
        .data
        .get("tool")
        .or_else(|| event.data.get("name"))
        .and_then(|v| v.as_str())
        .unwrap_or(event.kind.as_str())
        .to_string();
    let summary_opt: Option<ToolSummary> = event
        .data
        .get("summary")
        .and_then(|v| serde_json::from_value(v.clone()).ok());
    let args = event
        .data
        .get("arguments")
        .or_else(|| event.data.get("args"))
        .unwrap_or(&event.data);
    let output = event
        .data
        .get("output")
        .or_else(|| event.data.get("result"))
        .or_else(|| event.data.get("content"))
        .and_then(|v| v.as_str());
    let is_error = event
        .data
        .get("isError")
        .or_else(|| event.data.get("is_error"))
        .and_then(|v| v.as_bool())
        .unwrap_or(false)
        || event.kind.to_lowercase().contains("error");

    let lowered = event.kind.to_lowercase();
    let status = if is_error {
        ToolCallStatus::Error
    } else if lowered.contains("result") || lowered.contains("done") || lowered.contains("end") {
        ToolCallStatus::Success
    } else if lowered.contains("call") || lowered.contains("start") || lowered.contains("begin") {
        ToolCallStatus::Running
    } else {
        ToolCallStatus::Success
    };

    let mut item = build_friendly_from_block(&raw_name, args, summary_opt.as_ref(), output, is_error);
    item.raw_json = serde_json::to_string_pretty(&event.data).unwrap_or_default();
    item.status = status;
    item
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
    let pad_x = if cols.center < 640.0 {
        14.0
    } else {
        PAGE_PAD_X
    };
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
        let mut viewport = div()
            .relative()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .flex()
            .flex_col()
            .child(transcript_el);
        if show_jump_to_bottom {
            viewport = viewport.child(jump_to_bottom_button(cx));
        }
        frame = frame.child(viewport);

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
                        .child(crate::ui::approvals::render_host_approval_card(
                            app, approval, cx,
                        )),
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
            empty_hero(app, window, pad_x, cx)
                .flex_1()
                .min_h_0(),
        )
    }
}

/// Header da conversa (`44px`): breadcrumb `<projeto> / <sessão>`, alternador Conversa | Trajetória,
/// status chip e toggle do painel direito.
fn header(app: &Playground, cx: &mut Context<Playground>) -> Div {
    let p = palette();
    let project_name = app.active_project_name();
    let active_meta = app
        .active_session
        .as_ref()
        .and_then(|id| app.sessions.iter().find(|session| &session.id == id));
    let session_title = active_meta
        .map(|session| {
            if session.title.trim().is_empty() {
                "Nova conversa".to_string()
            } else {
                session.title.clone()
            }
        })
        .unwrap_or_else(|| {
            app.active_session
                .clone()
                .unwrap_or_else(|| "Nova conversa".to_string())
        });
    let streaming = app.sending || !app.live_text.is_empty();
    let show_sidebar_btn = app.layout.is_collapsed() || app.layout.is_narrow();
    let view = active_view();
    let has_session = app.active_session.is_some();

    let left = div()
        .flex()
        .items_center()
        .gap(px(8.))
        .min_w_0()
        .flex_1()
        .when(show_sidebar_btn, |this| {
            this.child(crate::ui::shell::sidebar_toggle_button(app, cx))
        })
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(6.))
                .min_w_0()
                .child(
                    div()
                        .text_size(px(13.))
                        .text_color(p.label_tertiary)
                        .truncate()
                        .child(project_name),
                )
                .child(
                    div()
                        .text_size(px(13.))
                        .text_color(p.label_caption)
                        .child("/"),
                )
                .child(
                    div()
                        .truncate()
                        .text_size(px(13.5))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(p.label_primary)
                        .child(session_title),
                ),
        );

    let right = div()
        .flex()
        .items_center()
        .gap(px(8.))
        .flex_none()
        .when(has_session, |this| {
            this.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(2.))
                    .p(px(2.))
                    .rounded(px(8.))
                    .bg(p.bg_layer_1)
                    .border_1()
                    .border_color(p.border_l1)
                    .child(view_tab(
                        "conversation-view-chat",
                        "Conversa",
                        view == ConversationView::Chat,
                        cx.listener(|_app, _event, _window, cx| {
                            set_active_view(ConversationView::Chat);
                            cx.notify();
                        }),
                    ))
                    .child(view_tab(
                        "conversation-view-trajectory",
                        "Trajetória",
                        view == ConversationView::Trajectory,
                        cx.listener(|_app, _event, _window, cx| {
                            set_active_view(ConversationView::Trajectory);
                            cx.notify();
                        }),
                    )),
            )
        })
        .when(streaming || app.last_turn_stats.is_some(), |this| {
            this.child(status_chip(
                streaming,
                app.elapsed_turn_ms(),
                app.last_turn_stats.as_ref().map(|s| s.duration_ms),
            ))
        })
        .child(rightbar_toggle(app, cx));

    div()
        .h(px(HEADER_H))
        .flex_none()
        .flex()
        .items_center()
        .justify_between()
        .gap(px(12.))
        .px(px(PAGE_PAD_X))
        .border_b_1()
        .border_color(p.border_l1)
        .child(left)
        .child(right)
}

fn view_tab(
    id: &'static str,
    label: &'static str,
    active: bool,
    on_click: impl Fn(&gpui::ClickEvent, &mut Window, &mut gpui::App) + 'static,
) -> gpui::Stateful<Div> {
    let p = palette();
    div()
        .id(id)
        .cursor_pointer()
        .flex()
        .items_center()
        .h(px(24.))
        .px(px(9.))
        .rounded(px(6.))
        .bg(if active {
            p.bg_layer_2
        } else {
            gpui::Rgba { a: 0., ..p.bg_base }
        })
        .text_size(px(12.))
        .font_weight(FontWeight::MEDIUM)
        .text_color(if active {
            p.label_primary
        } else {
            p.label_tertiary
        })
        .hover(|style| {
            style
                .bg(palette().interactive_bg_hover)
                .text_color(palette().label_primary)
        })
        .on_click(on_click)
        .child(label)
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
        .gap(px(7.))
        .h(px(28.))
        .px(px(10.))
        .rounded_full()
        .bg(p.specific_selector)
        .border_1()
        .border_color(p.border_l2)
        .child(icons::equalizer_bars(
            "header-eq",
            if streaming {
                p.state_business_primary
            } else {
                p.label_tertiary
            },
            streaming,
            12.0,
        ))
        .child(
            div()
                .font_family("monospace")
                .text_size(px(11.5))
                .font_weight(FontWeight::MEDIUM)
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
        .gap(px(7.))
        .h(px(28.))
        .px(px(11.))
        .rounded(px(8.))
        .border_1()
        .border_color(if shown { p.border_l3 } else { p.border_l2 })
        .bg(if shown {
            p.bg_layer_2
        } else {
            p.specific_selector
        })
        .text_size(px(12.5))
        .font_weight(FontWeight::MEDIUM)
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
                .size(px(6.5))
                .rounded_full()
                .bg(if has_attention {
                    p.approval_amber
                } else if shown {
                    p.state_success
                } else {
                    p.label_tertiary
                })
                .shadow(shadow_accent_glow()),
        )
        .child("Painel")
}

/// Botão circular flutuante (`↓`) no canto inferior direito do transcript quando rolado para cima.
fn jump_to_bottom_button(cx: &mut Context<Playground>) -> gpui::AnyElement {
    let p = palette();
    crate::ui::widgets::icon_tooltip(
        div()
            .id("conversation-jump-bottom")
            .cursor_pointer()
            .absolute()
            .bottom(px(16.))
            .right(px(20.))
            .flex()
            .items_center()
            .justify_center()
            .size(px(34.))
            .rounded_full()
            .bg(p.surface_floating)
            .border_1()
            .border_color(p.border_l3)
            .shadow(shadow_popover())
            .hover(|style| {
                style
                    .bg(palette().bg_layer_3)
                    .border_color(palette().border_l4)
            })
            .active(|style| style.bg(palette().interactive_bg_active))
            .on_click(cx.listener(|app, _event, _window, cx| {
                app.scroll_chat_to_bottom(cx);
            }))
            .child(icons::icon(IconKind::ArrowDown, 15., p.label_primary)),
        "conversation-jump-bottom",
        "Ir ao fim da conversa",
        cx,
    )
        .into_any_element()
}

/// Transcript rolável: conteúdo centralizado com follow inteligente via `app.chat_scroll`.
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
    let verbose = app.layout.verbose_timeline;
    let last_assistant_idx = messages.iter().rposition(|m| m.role == "assistant");
    let session_diffs = app.turn_diffs.get(&session);

    let max_offset = app.chat_scroll.max_offset().height;
    // O botão também aparece quando o transcript está longe do fim mesmo com o
    // acompanhamento ativo (ex.: rolagem por barra ou trackpad inercial).
    let distance_from_bottom = (app.chat_scroll.offset().y + max_offset).abs();
    let show_jump_to_bottom =
        max_offset > px(40.) && (!app.chat_following || distance_from_bottom > px(160.));

    let mut content = div().flex().flex_col().items_start().w_full();
    let mut previous_role: Option<&str> = None;

    for (index, message) in messages.iter().enumerate() {
        let gap = turn_gap(previous_role, message.role.as_str());
        let row: gpui::AnyElement = match message.role.as_str() {
            "user" => user_bubble(
                &session,
                index,
                &message.text,
                &message.created_at,
                bubble_max_w,
                cx,
            ),
            "tool" => {
                let item = if let Ok(val) = serde_json::from_str::<serde_json::Value>(&message.text)
                {
                    let name = tool_name(&message.text).unwrap_or_else(|| "tool".to_string());
                    let args = val.get("arguments").or_else(|| val.get("args")).unwrap_or(&val);
                    let output = val.get("output").or_else(|| val.get("result")).and_then(|v| v.as_str());
                    build_friendly_from_block(&name, args, None, output, false)
                } else {
                    FriendlyToolCall {
                        raw_name: "tool".to_string(),
                        title: "Ferramenta".to_string(),
                        description: tool_summary(&message.text),
                        target: None,
                        diff_stats: None,
                        formatted_input: None,
                        formatted_output: Some(message.text.clone()),
                        raw_json: message.text.clone(),
                        status: ToolCallStatus::Success,
                    }
                };
                render_single_tool_card(
                    app,
                    format!("msg-tool-{}-{}", session, index),
                    &item,
                    cx,
                )
                .into_any_element()
            }
            _ => {
                // Coleta tool calls persistidas em `message.blocks` ou preservadas em `completed_turn_tools`.
                let mut turn_tools = collect_message_tools(message);
                if turn_tools.is_empty()
                    && let Some(events) = app.completed_turn_tools.get(&(session.clone(), index))
                {
                    turn_tools = events.iter().map(build_friendly_from_event).collect();
                }
                let attach_diff = Some(index) == last_assistant_idx && !sending;
                assistant_block(
                    app,
                    &session,
                    index,
                    &message.text,
                    &turn_tools,
                    verbose,
                    app.turn_stats.get(&index),
                    if attach_diff { session_diffs } else { None },
                    cx,
                )
            }
        };
        content = content.child(div().w_full().mt(px(gap)).child(row));
        previous_role = Some(message.role.as_str());
    }

    // Eventos de tool call capturados ao vivo no stream SSE (antes da resposta em curso).
    if !app.tool_events.is_empty() {
        let gap = turn_gap(previous_role, "tool");
        let base_index = messages.len();
        let group_key = format!("{}::tool-group::{}", session, base_index);
        let items: Vec<FriendlyToolCall> =
            app.tool_events.iter().map(build_friendly_from_event).collect();
        let card = render_tool_group_card(
            app,
            group_key,
            &items,
            sending,
            app.elapsed_turn_ms(),
            verbose,
            cx,
        );
        content = content.child(div().w_full().mt(px(gap)).child(card));
        previous_role = Some("tool");
    }

    // Texto ao vivo do streaming, no fluxo do turno atual.
    if !live_text.is_empty() || sending {
        let gap = turn_gap(previous_role, "assistant");
        let active_tool = app
            .tool_events
            .last()
            .filter(|ev| ev.kind.contains("call"))
            .map(|ev| build_friendly_from_event(ev).title);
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
        .track_scroll(&app.chat_scroll)
        .on_scroll_wheel(cx.listener(|app, event: &ScrollWheelEvent, _window, cx| {
            let delta_y = f32::from(event.delta.pixel_delta(px(24.)).y);
            if delta_y > 0.5 {
                // Usuário rolou para cima: interrompe auto-follow imediatamente, mesmo durante streaming.
                if app.chat_following {
                    app.chat_following = false;
                    cx.notify();
                }
            } else if delta_y < -0.5 {
                let max_off = app.chat_scroll.max_offset().height;
                let cur_y = app.chat_scroll.offset().y;
                if max_off <= px(8.) || (cur_y + max_off).abs() <= px(32.) {
                    if !app.chat_following {
                        app.chat_following = true;
                        cx.notify();
                    }
                }
            }
        }))
        .flex()
        .flex_col()
        .items_center()
        .py(px(20.))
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

fn collect_message_tools(message: &HostMessage) -> Vec<FriendlyToolCall> {
    use ivvo_host::MessageBlock;
    let mut results_by_id = std::collections::HashMap::new();
    for block in &message.blocks {
        if let MessageBlock::ToolResult {
            call_id,
            content,
            is_error,
        } = block
        {
            results_by_id.insert(call_id.as_str(), (content.as_str(), *is_error));
        }
    }

    let mut out = Vec::new();
    for block in &message.blocks {
        if let MessageBlock::ToolCall {
            call_id,
            name,
            arguments,
            summary,
        } = block
        {
            let (res_content, is_error) = results_by_id
                .get(call_id.as_str())
                .copied()
                .map(|(c, e)| (Some(c), e))
                .unwrap_or((None, false));
            out.push(build_friendly_from_block(
                name,
                arguments,
                summary.as_ref(),
                res_content,
                is_error,
            ));
        }
    }
    out
}

/// Grupo colapsável de ferramentas do turno (`Trabalhou por Xs • N/N passos`).
fn render_tool_group_card(
    app: &Playground,
    group_key: String,
    items: &[FriendlyToolCall],
    running: bool,
    elapsed_ms: Option<u64>,
    verbose: bool,
    cx: &mut Context<Playground>,
) -> Div {
    let p = palette();
    let count = items.len();
    let done_count = items
        .iter()
        .filter(|i| i.status != ToolCallStatus::Running)
        .count();

    let default_open = running || verbose || count <= 4;
    let toggled = app.expanded_tool_groups.contains(&group_key);
    let expanded = if toggled { !default_open } else { default_open };
    let toggle_key = group_key.clone();

    let summary_label = if running {
        format!("Executando • {}/{} passos", done_count, count)
    } else if let Some(ms) = elapsed_ms.filter(|ms| *ms > 0) {
        format!(
            "Trabalhou por {} • {}/{} passos",
            format_elapsed_s(ms),
            done_count,
            count
        )
    } else if count == 1 {
        "1 etapa executada".to_string()
    } else {
        format!("{count}/{count} passos concluídos")
    };

    let mut group = div().flex().flex_col().w_full().min_w_0().gap(px(6.));
    group = group.child(
        div()
            .id(ElementId::from(SharedString::from(format!(
                "conversation-tool-group-{}",
                group_key
            ))))
            .cursor_pointer()
            .flex()
            .items_center()
            .gap(px(8.))
            .h(px(28.))
            .px(px(6.))
            .rounded(px(radius::SM))
            .hover(|style| style.bg(palette().interactive_bg_hover))
            .active(|style| style.bg(palette().interactive_bg_active))
            .on_click(cx.listener(move |app, _event, _window, cx| {
                if !app.expanded_tool_groups.remove(&toggle_key) {
                    app.expanded_tool_groups.insert(toggle_key.clone());
                }
                cx.notify();
            }))
            .when(running, |this| {
                this.child(icons::radial_dot_spinner(
                    format!("tg-spin-{}", group_key),
                    p.state_business_primary,
                ))
            })
            .child(icons::icon(
                if expanded {
                    IconKind::ChevronDown
                } else {
                    IconKind::ChevronRight
                },
                11.,
                p.label_tertiary,
            ))
            .child(
                div()
                    .text_size(px(12.5))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(p.label_secondary)
                    .child(summary_label),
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
            .border_color(p.border_l1)
            .p(px(10.));
        for (offset, item) in items.iter().enumerate() {
            let item_key = format!("{}::item::{}", group_key, offset);
            inner = inner.child(render_single_tool_card(app, item_key, item, cx));
        }
        group = group.child(inner);
    }

    group
}

/// Linha limpa e legível de ferramenta em linguagem natural.
fn render_single_tool_card(
    app: &Playground,
    key: String,
    item: &FriendlyToolCall,
    cx: &mut Context<Playground>,
) -> Div {
    let p = palette();
    let expanded = app.expanded_tools.contains(&key);
    let raw_key = format!("raw::{}", key);
    let show_raw = app.expanded_tools.contains(&raw_key);
    let toggle_key = key.clone();
    let toggle_raw_key = raw_key;

    let dot_color = match item.status {
        ToolCallStatus::Running => p.state_business_primary,
        ToolCallStatus::Success => p.state_success,
        ToolCallStatus::Error => p.state_error,
    };

    let header = div()
        .id(ElementId::from(SharedString::from(format!(
            "tool-row-{}",
            key
        ))))
        .cursor_pointer()
        .flex()
        .items_center()
        .gap(px(8.))
        .min_h(px(28.))
        .px(px(6.))
        .py(px(3.))
        .rounded(px(radius::SM))
        .min_w_0()
        .hover(|style| style.bg(palette().interactive_bg_hover))
        .active(|style| style.bg(palette().interactive_bg_active))
        .on_click(cx.listener(move |app, _event, _window, cx| {
            if !app.expanded_tools.remove(&toggle_key) {
                app.expanded_tools.insert(toggle_key.clone());
            }
            cx.notify();
        }))
        .child(div().size(px(5.)).rounded_full().flex_none().bg(dot_color))
        .child(icons::icon(
            tool_icon_kind(&item.raw_name),
            14.,
            p.label_secondary,
        ))
        .child(
            div()
                .text_size(px(12.5))
                .font_weight(FontWeight::MEDIUM)
                .text_color(p.label_primary)
                .flex_none()
                .child(item.title.clone()),
        )
        .when_some(item.target.clone(), |this, target| {
            this.child(
                div()
                    .px(px(6.))
                    .py(px(1.))
                    .rounded(px(4.))
                    .bg(p.bg_layer_2)
                    .border_1()
                    .border_color(p.border_l1)
                    .font_family("monospace")
                    .text_size(px(11.5))
                    .text_color(p.label_secondary)
                    .truncate()
                    .child(target),
            )
        })
        .when(item.target.is_none(), |this| {
            this.child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(px(12.))
                    .text_color(p.label_tertiary)
                    .child(item.description.clone()),
            )
        })
        .when_some(item.diff_stats, |this, (added, removed)| {
            this.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(4.))
                    .font_family("monospace")
                    .text_size(px(11.))
                    .flex_none()
                    .child(div().text_color(p.diff_add_fg).child(format!("+{added}")))
                    .child(div().text_color(p.diff_del_fg).child(format!("-{removed}"))),
            )
        })
        .child(div().flex_1())
        .child(icons::icon(
            if expanded {
                IconKind::ChevronDown
            } else {
                IconKind::ChevronRight
            },
            10.,
            p.label_caption,
        ));

    let mut card = div()
        .flex()
        .flex_col()
        .w_full()
        .min_w_0()
        .gap(px(4.))
        .child(header);

    if expanded {
        let mut body = div()
            .id(ElementId::from(SharedString::from(format!(
                "tool-body-{}",
                key
            ))))
            .flex()
            .flex_col()
            .gap(px(8.))
            .w_full()
            .rounded(px(radius::MD))
            .border_1()
            .border_color(p.border_l1)
            .p(px(10.))
            .bg(p.markdown_code_block)
            .max_h(px(260.))
            .overflow_y_scroll();

        if let Some(input) = &item.formatted_input {
            body = body.child(io_block("Entrada", input));
        }
        if let Some(output) = &item.formatted_output {
            body = body.child(io_block("Saída", output));
        }
        if !item.raw_json.trim().is_empty() {
            body = body.child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .child(
                        div()
                            .id(SharedString::from(format!("tool-raw-toggle-{}", key)))
                            .cursor_pointer()
                            .flex()
                            .items_center()
                            .gap(px(5.))
                            .text_size(px(11.))
                            .text_color(p.label_caption)
                            .hover(|style| style.text_color(palette().label_primary))
                            .on_click(cx.listener(move |app, _event, _window, cx| {
                                if !app.expanded_tools.remove(&toggle_raw_key) {
                                    app.expanded_tools.insert(toggle_raw_key.clone());
                                }
                                cx.notify();
                            }))
                            .child(if show_raw { "▾" } else { "▸" })
                            .child("JSON bruto"),
                    )
                    .when(show_raw, |this| {
                        this.child(
                            div()
                                .font_family("monospace")
                                .text_size(px(11.))
                                .line_height(px(16.))
                                .text_color(p.label_tertiary)
                                .child(item.raw_json.clone()),
                        )
                    }),
            );
        }

        card = card.child(body.with_animation(
            SharedString::from(format!("tool-anim-{}", key)),
            Animation::new(DURATION_FAST).with_easing(ease_out_emil),
            |element, delta| element.opacity(delta),
        ));
    }

    card
}

fn io_block(label: &'static str, body: &str) -> Div {
    let p = palette();
    div()
        .flex()
        .flex_col()
        .gap(px(3.))
        .min_w_0()
        .child(
            div()
                .text_size(px(10.5))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(p.label_caption)
                .child(label),
        )
        .child(
            div()
                .font_family("monospace")
                .text_size(px(11.5))
                .line_height(px(17.))
                .text_color(p.label_secondary)
                .child(body.to_string()),
        )
}

/// Barra de arquivos alterados no turno (`N files changed +X -Y >` + `[Review]`).
fn turn_diff_bar(turns: &[TurnDiff], cx: &mut Context<Playground>) -> Div {
    let p = palette();
    let files_count: usize = turns.iter().map(|t| t.files.len()).sum();
    let added: usize = turns.iter().map(|t| t.total_added).sum();
    let removed: usize = turns.iter().map(|t| t.total_removed).sum();

    div()
        .flex()
        .items_center()
        .justify_between()
        .gap(px(12.))
        .w_full()
        .px(px(12.))
        .py(px(8.))
        .rounded(px(10.))
        .bg(p.bg_layer_1)
        .border_1()
        .border_color(p.border_l2)
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(10.))
                .child(icons::icon(IconKind::Edit, 13.5, p.label_secondary))
                .child(
                    div()
                        .text_size(px(12.5))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(p.label_primary)
                        .child(if files_count == 1 {
                            "1 arquivo alterado".to_string()
                        } else {
                            format!("{files_count} arquivos alterados")
                        }),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .font_family("monospace")
                        .text_size(px(12.))
                        .child(div().text_color(p.diff_add_fg).child(format!("+{added}")))
                        .child(div().text_color(p.diff_del_fg).child(format!("-{removed}"))),
                ),
        )
        .child(
            div()
                .id("conversation-diff-review-btn")
                .cursor_pointer()
                .flex()
                .items_center()
                .gap(px(5.))
                .h(px(26.))
                .px(px(10.))
                .rounded(px(6.))
                .bg(p.bg_layer_2)
                .border_1()
                .border_color(p.border_l3)
                .text_size(px(12.))
                .font_weight(FontWeight::MEDIUM)
                .text_color(p.label_primary)
                .hover(|style| style.bg(palette().bg_layer_3))
                .on_click(cx.listener(|app, _event, _window, cx| {
                    app.show_diffs_in_files = true;
                    app.rightbar_tab = RightbarTab::Files;
                    app.layout.open_rightbar(RightbarMode::Normal);
                    cx.notify();
                }))
                .child("Review")
                .child(icons::icon(IconKind::ChevronRight, 11., p.label_secondary)),
        )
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

/// Bolha da mensagem do usuário: alinhada à direita, cápsula com a cor de superfície do tema,
/// com timestamp relativo e ações de copiar / reenviar abaixo.
fn user_bubble(
    session: &str,
    index: usize,
    text: &str,
    created_at: &str,
    bubble_max_w: f32,
    cx: &mut Context<Playground>,
) -> gpui::AnyElement {
    let p = palette();
    let group_name: SharedString = format!("user-msg-{}-{}", session, index).into();
    let copy_id: SharedString = format!("copy-user-msg-{}-{}", session, index).into();
    let retry_id: SharedString = format!("retry-user-msg-{}-{}", session, index).into();
    let anim_id: SharedString = format!("anim-user-msg-{}-{}", session, index).into();
    let age = format_relative_age(created_at);
    let retry_text = text.to_string();

    let actions = div()
        .flex()
        .items_center()
        .gap(px(6.))
        .when(!age.is_empty(), |this| {
            this.child(div().text_size(px(11.)).text_color(p.label_caption).child(age))
        })
        .child(copy_action(
            copy_id,
            group_name.clone(),
            text.to_string(),
            cx,
        ))
        .child(
            div()
                .id(retry_id)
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
                .group_hover(group_name.clone(), |style| style.opacity(1.))
                .hover(|style| {
                    style
                        .bg(palette().interactive_bg_hover)
                        .text_color(palette().label_primary)
                })
                .on_click(cx.listener(move |app, _event, window, cx| {
                    app.draft = retry_text.clone();
                    app.focus.focus(window);
                    cx.notify();
                }))
                .child("Reenviar"),
        );

    div()
        .group(group_name)
        .flex()
        .flex_col()
        .items_end()
        .w_full()
        .gap(px(4.))
        .child(
            div()
                .max_w(px(bubble_max_w))
                .min_w_0()
                .rounded(px(16.))
                .px(px(16.))
                .py(px(11.))
                .bg(p.specific_bubble_highlight)
                .border_1()
                .border_color(p.border_l2)
                .text_size(px(14.))
                .line_height(px(22.))
                .text_color(p.label_primary)
                .child(text.to_string()),
        )
        .child(actions)
        .with_animation(
            anim_id,
            Animation::new(DURATION_NORMAL).with_easing(ease_out_emil),
            |element, delta| element.opacity(delta),
        )
        .into_any_element()
}

/// Bloco do assistente: ferramentas do turno (quando houver), Markdown nativo,
/// barra de diff do turno (quando houver) e telemetria.
#[allow(clippy::too_many_arguments)]
fn assistant_block(
    app: &Playground,
    session: &str,
    index: usize,
    text: &str,
    turn_tools: &[FriendlyToolCall],
    verbose: bool,
    stats: Option<&TurnStats>,
    turn_diffs: Option<&Vec<TurnDiff>>,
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

    let mut col = div()
        .group(group_name)
        .flex()
        .flex_col()
        .w_full()
        .min_w_0()
        .gap(px(8.));

    if !turn_tools.is_empty() {
        col = col.child(render_tool_group_card(
            app,
            format!("{}::msg-tools::{}", session, index),
            turn_tools,
            false,
            stats.map(|s| s.duration_ms),
            verbose,
            cx,
        ));
    }

    if !text.trim().is_empty() {
        col = col.child(crate::ui::markdown::render(
            &scope_key, text, false, verbose, cx,
        ));
    }

    if let Some(diffs) = turn_diffs.filter(|d| !d.is_empty()) {
        col = col.child(turn_diff_bar(diffs, cx));
    }

    col.child(footer)
        .with_animation(
            anim_id,
            Animation::new(DURATION_NORMAL).with_easing(ease_out_emil),
            |element, delta| element.opacity(delta),
        )
        .into_any_element()
}

/// Texto ao vivo do streaming com barra autoral de trabalho e Markdown incremental.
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
        tool.to_string()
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
        .min_h(px(40.))
        .px(px(14.))
        .py(px(8.))
        .rounded(px(radius::MD))
        .bg(p.bg_layer_1)
        .border_1()
        .border_color(p.border_l2)
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(10.))
                .child(icons::radial_dot_spinner("live-spinner", p.state_business_primary))
                .child(
                    div()
                        .text_size(px(13.))
                        .font_weight(FontWeight::MEDIUM)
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
                    .text_size(px(11.5))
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
                .border_color(p.border_l3)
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
                        .font_weight(FontWeight::SEMIBOLD)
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

/// Estado vazio fiel à Imagem 1: gravura oficial centralizada, saudação ao usuário
/// e compositor ancorado embaixo (`max_w: 760px`).
fn empty_hero(
    app: &Playground,
    window: &Window,
    pad_x: f32,
    cx: &mut Context<Playground>,
) -> Div {
    let p = palette();
    let user = display_user_name();
    let greeting = format!("Olá {user}, o que vamos construir hoje?");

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
            "Diagnosticar backend",
            "Verifique o estado do backend, modelos disponíveis e latência.",
        ),
    ];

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
                        .h(px(28.))
                        .px(px(12.))
                        .rounded_full()
                        .bg(p.card_fill)
                        .border_1()
                        .border_color(p.border_l1)
                        .text_size(px(12.))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(p.label_secondary)
                        .hover(|style| {
                            let p = palette();
                            style
                                .bg(p.card_fill_hover)
                                .border_color(p.border_l2)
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
                            move |element, delta| element.opacity(stagger_progress(delta, delay)),
                        )
                }),
        );

    div()
        .flex()
        .flex_col()
        .items_center()
        .justify_between()
        .size_full()
        .px(px(pad_x))
        .pb(px(24.))
        .child(
            div()
                .flex_1()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(px(18.))
                .child(
                    img(brand_image_source()).rounded(px(18.))
                        .size(px(74.))
                        .object_fit(ObjectFit::Contain)
                        .opacity(0.92),
                )
                .child(
                    div()
                        .text_center()
                        .text_size(px(22.))
                        .line_height(px(30.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(p.label_primary)
                        .child(greeting),
                )
                .child(chips),
        )
        .child(
            div()
                .w_full()
                .max_w(px(760.))
                .flex()
                .flex_col()
                .gap(px(8.))
                .child(crate::ui::composer::composer(app, window, true, cx))
                .child(
                    div()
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
                        .child("Ctrl+/ atalhos"),
                ),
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
        .pb(px(18.))
        .pt(px(4.))
        .child(
            div()
                .w_full()
                .max_w(px(column_max_w.min(820.0)))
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
                                .font_weight(FontWeight::SEMIBOLD)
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
                let expanded = app.expanded_tools.contains(&key);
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
                            .on_click(cx.listener(move |app, _event, _window, cx| {
                                if !app.expanded_tools.remove(&toggle_key) {
                                    app.expanded_tools.insert(toggle_key.clone());
                                }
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
                                    .font_weight(FontWeight::MEDIUM)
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
                .font_weight(FontWeight::SEMIBOLD)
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

    #[test]
    fn friendly_tool_call_never_leaks_raw_json_on_summary() {
        let item = build_friendly_from_block(
            "edit_file",
            &serde_json::json!({"path": "src/main.rs", "old_string": "a", "new_string": "b"}),
            None,
            Some("ok"),
            false,
        );
        assert_eq!(item.title, "Editar código");
        assert_eq!(item.target.as_deref(), Some("src/main.rs"));
        assert!(!item.description.contains('{'));
    }
}
