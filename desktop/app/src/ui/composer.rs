use base64::{Engine, engine::general_purpose::STANDARD};
use std::cell::RefCell;
use std::sync::Arc;

use gpui::prelude::*;
use gpui::{
    Animation, AnimationExt, ClipboardEntry, ClipboardItem, Context, Div, FocusHandle,
    HighlightStyle, Hsla, Image, ImageFormat, KeyDownEvent, MouseButton, MouseDownEvent, Pixels,
    Point, SharedString, StatefulInteractiveElement, StyledText, TextRun, Window, deferred, div,
    img, px,
};

use crate::api::ApprovalMode;
use crate::app::{Playground, RightbarTab, Section};
use crate::theme::{ThemeMode, alpha_of, mode, palette, radius, set_mode};
use crate::ui::icons::{self, IconKind};
use crate::ui::layout::RightbarMode;
use crate::ui::motion::{
    DURATION_CURSOR, DURATION_POPOVER, ease_out_emil, shadow_composer, shadow_popover,
};

/// Paleta ativa (respeita a troca de tema em runtime).
fn pal() -> &'static crate::theme::Palette {
    palette()
}

/// Estado de edição do compositor (cursor, histórico, undo e menus flutuantes).
#[derive(Default)]
pub struct ComposerState {
    /// Posição do cursor em índice de `char` (não byte) dentro do draft.
    cursor: usize,
    /// Drafts enviados, do mais antigo ao mais recente.
    history: Vec<String>,
    /// Posição atual na navegação de histórico (`None` = fora do histórico).
    history_pos: Option<usize>,
    /// Último draft visto em render, para detectar limpezas externas (envio).
    last_seen: String,
    /// Pilha de undo para desfazer edições e limpezas acidentais.
    undo_stack: Vec<(String, usize)>,
    /// Índice selecionado nos popups de `/` ou `@`.
    popup_index: usize,
    /// Posição de `@` dispensada por Escape para não reabrir até editar.
    dismissed_mention_at: Option<usize>,
    /// Indica se o menu rápido do botão `+` está aberto.
    plus_menu_open: bool,
    /// Imagens coladas (Ctrl+V) aguardando envio com a próxima mensagem.
    pending_images: Vec<PendingImage>,
    /// Índice da imagem aberta no preview (popover), se houver.
    image_preview: Option<usize>,
    /// Chave da última ancoragem de scroll aplicada (draft + cursor), para não
    /// brigar com o scroll manual do usuário entre renders sem mudança.
    scroll_anchor_key: Option<(String, usize, Pixels, Pixels)>,
}

/// Imagem colada no compositor e aguardando envio.
#[derive(Clone)]
pub struct PendingImage {
    /// Imagem pronta para render via `gpui::img`.
    pub image: Arc<Image>,
    /// Rótulo curto exibido no chip (ex.: `imagem.png`).
    pub label: String,
}

thread_local! {
    static COMPOSER_STATE: RefCell<ComposerState> = RefCell::new(ComposerState::default());
    /// Fonte do texto do campo, capturada durante o render para medir com a
    /// mesma métrica usada para desenhar o texto.
    static FIELD_FONT: RefCell<Option<gpui::Font>> = const { RefCell::new(None) };
}

const HISTORY_LIMIT: usize = 100;
const UNDO_LIMIT: usize = 50;

/// Métricas do card do compositor.
const CARD_RADIUS: f32 = 16.0;
const FIELD_MIN_HEIGHT: f32 = 44.0;
const FIELD_HERO_MIN_HEIGHT: f32 = 44.0;
const FIELD_MAX_HEIGHT: f32 = 220.0;
const SEND_SIZE: f32 = 32.0;
const PILL_HEIGHT: f32 = 28.0;

/// Definição de um comando slash (`/`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SlashCommand {
    pub name: &'static str,
    pub description: &'static str,
}

pub const SLASH_COMMANDS: &[SlashCommand] = &[
    SlashCommand {
        name: "model",
        description: "Escolher modelo ativo para a sessão",
    },
    SlashCommand {
        name: "new",
        description: "Criar uma nova sessão",
    },
    SlashCommand {
        name: "plan",
        description: "Alternar modo plano e abrir o painel Plano",
    },
    SlashCommand {
        name: "files",
        description: "Abrir navegador de arquivos do workspace",
    },
    SlashCommand {
        name: "terminal",
        description: "Abrir terminal local no painel direito",
    },
    SlashCommand {
        name: "proxy",
        description: "Ir para o painel consolidado do Backend",
    },
    SlashCommand {
        name: "settings",
        description: "Abrir Configurações",
    },
    SlashCommand {
        name: "shortcuts",
        description: "Mostrar referência rápida de atalhos",
    },
    SlashCommand {
        name: "theme",
        description: "Alternar tema Escuro / Claro",
    },
    SlashCommand {
        name: "clear",
        description: "Limpar rascunho atual",
    },
];

/// Item exibido no autocomplete de menções `@`.
#[derive(Clone, Debug, PartialEq, Eq)]
struct MentionCandidate {
    kind: &'static str,
    label: String,
    token_target: String,
    meta: String,
}

/// Executa `f` com o estado do compositor, se o `RefCell` estiver livre.
fn with_state<T>(f: impl FnOnce(&mut ComposerState) -> T) -> Option<T> {
    COMPOSER_STATE.with(|cell| cell.try_borrow_mut().ok().map(|mut state| f(&mut state)))
}

/// Salva um snapshot na pilha de undo antes de uma alteração destrutiva/edição.
fn push_undo(state: &mut ComposerState, draft: &str) {
    if state
        .undo_stack
        .last()
        .is_some_and(|(prev, _)| prev == draft)
    {
        return;
    }
    state.undo_stack.push((draft.to_string(), state.cursor));
    if state.undo_stack.len() > UNDO_LIMIT {
        state.undo_stack.remove(0);
    }
}

/// Desfaz a última alteração salva em `undo_stack`.
fn pop_undo(state: &mut ComposerState, draft: &mut String) -> bool {
    let Some((previous, prev_cursor)) = state.undo_stack.pop() else {
        return false;
    };
    *draft = previous;
    state.cursor = prev_cursor.min(draft.chars().count());
    state.history_pos = None;
    state.last_seen = draft.clone();
    true
}

/// Índice de byte correspondente ao índice de `char` `char_idx`.
fn byte_index(text: &str, char_idx: usize) -> usize {
    text.char_indices()
        .nth(char_idx)
        .map(|(byte, _)| byte)
        .unwrap_or(text.len())
}

/// Insere `text` na posição do cursor, normalizando quebras de linha.
fn insert_text(draft: &mut String, cursor: &mut usize, text: &str) {
    let normalized = text.replace("\r\n", "\n").replace('\r', "\n");
    let at = byte_index(draft, *cursor);
    draft.insert_str(at, &normalized);
    *cursor += normalized.chars().count();
}

/// Remove o `char` imediatamente antes (backspace) ou depois (delete) do cursor.
fn remove_char(draft: &mut String, cursor: &mut usize, before: bool) {
    let len = draft.chars().count();
    let target = if before {
        if *cursor == 0 {
            return;
        }
        *cursor -= 1;
        *cursor
    } else {
        if *cursor >= len {
            return;
        }
        *cursor
    };
    let start = byte_index(draft, target);
    let end = byte_index(draft, target + 1);
    draft.replace_range(start..end, "");
}

/// Remove a palavra imediatamente antes do cursor (`Ctrl+Backspace` / `Alt+Backspace`).
fn remove_word_before(draft: &mut String, cursor: &mut usize) {
    if *cursor == 0 {
        return;
    }
    let start_char = word_start(draft, *cursor);
    let start_byte = byte_index(draft, start_char);
    let end_byte = byte_index(draft, *cursor);
    draft.replace_range(start_byte..end_byte, "");
    *cursor = start_char;
}

/// Move o cursor para o início da palavra anterior (Ctrl+←/Alt+←).
fn word_start(text: &str, cursor: usize) -> usize {
    let chars: Vec<char> = text.chars().collect();
    let mut i = cursor.min(chars.len());
    while i > 0 && chars[i - 1].is_whitespace() {
        i -= 1;
    }
    while i > 0 && !chars[i - 1].is_whitespace() {
        i -= 1;
    }
    i
}

/// Move o cursor para o fim da palavra seguinte (Ctrl+→/Alt+→).
fn word_end(text: &str, cursor: usize) -> usize {
    let chars: Vec<char> = text.chars().collect();
    let mut i = cursor.min(chars.len());
    while i < chars.len() && chars[i].is_whitespace() {
        i += 1;
    }
    while i < chars.len() && !chars[i].is_whitespace() {
        i += 1;
    }
    i
}

/// Converte índice de `char` em (linha, coluna) considerando `\n`.
fn cursor_line_col(draft: &str, cursor: usize) -> (usize, usize) {
    let mut line = 0;
    let mut col = 0;
    for (index, ch) in draft.chars().enumerate() {
        if index >= cursor {
            break;
        }
        if ch == '\n' {
            line += 1;
            col = 0;
        } else {
            col += 1;
        }
    }
    (line, col)
}

/// Move o cursor verticalmente em textos multilinha; retorna `None` se já está
/// na primeira linha (quando `up == true`) ou na última linha (`up == false`).
pub fn move_cursor_vertical(draft: &str, cursor: usize, up: bool) -> Option<usize> {
    let lines: Vec<&str> = draft.split('\n').collect();
    if lines.len() <= 1 {
        return None;
    }
    let (line_idx, col) = cursor_line_col(draft, cursor);
    let target_line = if up {
        if line_idx == 0 {
            return None;
        }
        line_idx - 1
    } else {
        if line_idx + 1 >= lines.len() {
            return None;
        }
        line_idx + 1
    };

    let mut offset = 0;
    for line in &lines[..target_line] {
        offset += line.chars().count() + 1;
    }
    let target_col = col.min(lines[target_line].chars().count());
    Some(offset + target_col)
}

const FIELD_LINE_HEIGHT: f32 = 20.0;

fn shape_field_line(text: &str, width: Pixels, window: &Window) -> Option<gpui::WrappedLine> {
    let font = FIELD_FONT.with(|font| font.borrow().clone())?;
    let run = TextRun {
        len: text.len(),
        font,
        color: Hsla::default(),
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    window
        .text_system()
        .shape_text(text.to_string().into(), px(14.), &[run], Some(width), None)
        .ok()?
        .into_iter()
        .next()
}

fn hit_test_cursor(
    draft: &str,
    mut position: Point<Pixels>,
    width: Pixels,
    window: &Window,
) -> usize {
    let height = px(FIELD_LINE_HEIGHT);
    position.y = position.y.max(px(0.));
    let mut cursor = 0;
    for line in draft.split('\n') {
        let layout = shape_field_line(line, width, window);
        let line_height = height
            * layout
                .as_ref()
                .map_or(1, |line| line.wrap_boundaries().len() + 1) as f32;
        if position.y < line_height {
            let byte = layout.map_or(0, |line| {
                line.closest_index_for_position(position, height)
                    .unwrap_or_else(|edge| edge)
            });
            return cursor + line.get(..byte).map_or(0, |prefix| prefix.chars().count());
        }
        position.y -= line_height;
        cursor += line.chars().count() + 1;
    }
    draft.chars().count()
}

fn visual_row_of_cursor(draft: &str, mut cursor: usize, width: Pixels, window: &Window) -> usize {
    let height = px(FIELD_LINE_HEIGHT);
    let mut rows = 0;
    for line in draft.split('\n') {
        let count = line.chars().count();
        if cursor <= count {
            let byte = byte_index(line, cursor);
            let display = if cursor == count {
                format!("{line} ")
            } else {
                line.to_string()
            };
            return rows
                + shape_field_line(&display, width, window)
                    .and_then(|line| line.position_for_index(byte, height))
                    .map_or(0, |position| (position.y / height) as usize);
        }
        rows += shape_field_line(line, width, window)
            .map_or(1, |line| line.wrap_boundaries().len() + 1);
        cursor -= count + 1;
    }
    rows
}

// Mantém a requisição JSON abaixo do limite de 2 MiB do host.
const PASTED_IMAGE_BUDGET: usize = 1_400_000;

fn enqueue_pasted_image(app: &mut Playground, image: Image, cx: &mut Context<Playground>) {
    let ext = match image.format {
        ImageFormat::Png => "png",
        ImageFormat::Jpeg => "jpg",
        ImageFormat::Gif => "gif",
        ImageFormat::Webp => "webp",
        _ => {
            app.notify_toast(
                "Não foi possível colar a imagem: use PNG, JPEG, GIF ou WebP.",
                cx,
            );
            return;
        }
    };
    let accepted = with_state(|state| {
        let queued: usize = state
            .pending_images
            .iter()
            .map(|item| item.image.bytes.len())
            .sum();
        if image.bytes.is_empty() || queued.saturating_add(image.bytes.len()) > PASTED_IMAGE_BUDGET
        {
            return false;
        }
        state.pending_images.push(PendingImage {
            image: Arc::new(image),
            label: format!("imagem-{}.{ext}", state.pending_images.len() + 1),
        });
        true
    })
    .unwrap_or(false);
    if !accepted {
        app.notify_toast(
            "Não foi possível colar a imagem: a fila aceita até 1,4 MB.",
            cx,
        );
    }
}

pub fn has_pending_images() -> bool {
    with_state(|state| !state.pending_images.is_empty()).unwrap_or(false)
}

pub fn take_pending_images() -> Vec<PendingImage> {
    with_state(|state| {
        state.image_preview = None;
        std::mem::take(&mut state.pending_images)
    })
    .unwrap_or_default()
}

pub fn restore_pending_images(mut images: Vec<PendingImage>) {
    with_state(|state| {
        images.append(&mut state.pending_images);
        state.pending_images = images;
        state.image_preview = None;
    });
}

impl PendingImage {
    pub fn attachment(&self) -> novidia_host::AttachmentInput {
        novidia_host::AttachmentInput {
            name: self.label.clone(),
            content: Some(STANDARD.encode(&self.image.bytes)),
            path: None,
            encoding: novidia_host::AttachmentEncoding::Base64,
        }
    }
}

/// Fecha o preview de imagem, se aberto; retorna `true` se fechou algo.
pub fn close_image_preview() -> bool {
    with_state(|state| {
        if state.image_preview.take().is_some() {
            true
        } else {
            false
        }
    })
    .unwrap_or(false)
}

/// Guarda um draft enviado no histórico, do mais recente no fim.
fn push_history(state: &mut ComposerState, text: &str) {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return;
    }
    if state.history.last().is_some_and(|last| last == trimmed) {
        return;
    }
    state.history.push(trimmed.to_string());
    if state.history.len() > HISTORY_LIMIT {
        state.history.remove(0);
    }
}

/// Navega no histórico de drafts (↑ recua, ↓ avança; ↓ no fim restaura vazio).
fn history_step(state: &mut ComposerState, draft: &mut String, up: bool) {
    if state.history.is_empty() {
        return;
    }
    let cursor = &mut state.cursor;
    let pos = match state.history_pos {
        None => {
            if up {
                state.history.len() - 1
            } else {
                return;
            }
        }
        Some(pos) => {
            if up {
                if pos == 0 {
                    return;
                }
                pos - 1
            } else if pos + 1 < state.history.len() {
                pos + 1
            } else {
                state.history_pos = None;
                draft.clear();
                *cursor = 0;
                return;
            }
        }
    };
    state.history_pos = Some(pos);
    *draft = state.history[pos].clone();
    *cursor = draft.chars().count();
}

/// Extrai a consulta `/` ativa quando o draft começa com `/` sem quebras nem espaços.
pub fn active_slash_query(draft: &str) -> Option<&str> {
    let rest = draft.strip_prefix('/')?;
    if rest.contains('\n') || rest.contains(' ') {
        return None;
    }
    Some(rest)
}

/// Filtra os comandos slash pelo prefixo/trecho digitado após `/`.
pub fn filter_slash_commands(query: &str) -> Vec<&'static SlashCommand> {
    let needle = query.trim().to_lowercase();
    SLASH_COMMANDS
        .iter()
        .filter(|cmd| {
            needle.is_empty()
                || cmd.name.starts_with(&needle)
                || cmd.name.contains(&needle)
                || cmd.description.to_lowercase().contains(&needle)
        })
        .collect()
}

/// Detecta uma menção `@<query>` imediatamente antes do cursor (`char` index).
/// Retorna `(at_char_index, query)`.
pub fn active_mention_query(draft: &str, cursor: usize) -> Option<(usize, String)> {
    let chars: Vec<char> = draft.chars().collect();
    let end = cursor.min(chars.len());
    let mut pos = end;
    while pos > 0 {
        let ch = chars[pos - 1];
        if ch.is_whitespace() {
            return None;
        }
        if ch == '@' {
            let at_idx = pos - 1;
            if at_idx == 0 || chars[at_idx - 1].is_whitespace() {
                let query: String = chars[pos..end].iter().collect();
                return Some((at_idx, query));
            }
            return None;
        }
        pos -= 1;
    }
    None
}

/// Formata um caminho ou rótulo como token de menção `@... `.
pub fn format_mention_token(target: &str) -> String {
    if target.chars().any(char::is_whitespace) {
        format!("@\"{}\" ", target)
    } else {
        format!("@{} ", target)
    }
}

fn mention_candidates(app: &Playground, query: &str) -> Vec<MentionCandidate> {
    let needle = query.trim().to_lowercase();
    let mut results = Vec::new();

    for entry in &app.workspace_files {
        if !needle.is_empty()
            && !entry.path.to_lowercase().contains(&needle)
            && !entry.name.to_lowercase().contains(&needle)
        {
            continue;
        }
        let target = if entry.kind == "dir" {
            format!("{}/", entry.path.trim_end_matches('/'))
        } else {
            entry.path.clone()
        };
        results.push(MentionCandidate {
            kind: if entry.kind == "dir" { "dir" } else { "arq" },
            label: entry.path.clone(),
            token_target: target,
            meta: if entry.kind == "dir" {
                "Diretório".to_string()
            } else {
                crate::ui::widgets::bytes(entry.size as i64)
            },
        });
        if results.len() >= 8 {
            return results;
        }
    }

    for session in &app.sessions {
        let title = if session.title.trim().is_empty() {
            "Sessão".to_string()
        } else {
            session.title.clone()
        };
        if !needle.is_empty()
            && !title.to_lowercase().contains(&needle)
            && !session.id.to_lowercase().contains(&needle)
        {
            continue;
        }
        results.push(MentionCandidate {
            kind: "ses",
            label: title.clone(),
            token_target: format!("sessao:{}", session.id),
            meta: "Sessão".to_string(),
        });
        if results.len() >= 8 {
            break;
        }
    }

    results
}

/// Sincroniza o estado do módulo com o draft atual do `Playground`.
pub fn sync_with_draft(draft: &str) {
    with_state(|state| {
        if state.last_seen == draft {
            return;
        }
        if !state.last_seen.is_empty() && draft.is_empty() {
            let sent = state.last_seen.clone();
            push_history(state, &sent);
            state.cursor = 0;
            state.history_pos = None;
            state.popup_index = 0;
            state.dismissed_mention_at = None;
        }
        let len = draft.chars().count();
        if state.cursor > len || (state.last_seen.is_empty() && !draft.is_empty()) {
            state.cursor = len;
        }
        state.last_seen = draft.to_string();
    });
}

/// Indica se o botão de envio pode disparar uma nova mensagem.
pub fn can_send_draft(sending: bool, draft: &str) -> bool {
    !sending && !draft.trim().is_empty()
}

/// Rótulo amigável para cada modo de aprovação.
pub fn approval_mode_label(mode: ApprovalMode) -> &'static str {
    match mode {
        ApprovalMode::Normal => "Normal",
        ApprovalMode::AcceptEdits => "Accept Edits",
        ApprovalMode::Yolo => "Auto Approve (YOLO)",
    }
}

fn approval_mode_description(mode: ApprovalMode) -> &'static str {
    match mode {
        ApprovalMode::Normal => "Pede confirmação antes de editar arquivos ou rodar comandos.",
        ApprovalMode::AcceptEdits => "Aprova edições de arquivo automaticamente; confirma comandos.",
        ApprovalMode::Yolo => "Aprova automaticamente ferramentas e comandos nesta sessão.",
    }
}

/// Campo de entrada da conversa no padrão Obsidian Monochrome: barra de contexto
/// superior (`Este computador · 📁 projeto · ⎇ branch`), área de texto auto-expansível
/// com soft-wrapping nativo, barra de ações inferior com seletor de modelo, `+`,
/// `ContextMeter`, dropdown de Modo de Aprovação e botão circular de envio.
pub fn composer(
    app: &Playground,
    window: &Window,
    hero_mode: bool,
    cx: &mut Context<Playground>,
) -> impl IntoElement {
    let p = pal();
    let focus = app.focus.clone();
    let is_focused = focus.is_focused(window);
    let sending = app.sending;
    let streaming = sending || !app.live_text.is_empty();
    let can_send = !sending && (can_send_draft(false, &app.draft) || has_pending_images());
    let min_height = if hero_mode {
        FIELD_HERO_MIN_HEIGHT
    } else {
        FIELD_MIN_HEIGHT
    };

    sync_with_draft(&app.draft);

    let (cursor, cursor_line, cursor_col, popup_index, dismissed_mention_at, plus_open) =
        with_state(|state| {
            let (line, col) = cursor_line_col(&app.draft, state.cursor);
            (
                state.cursor,
                line,
                col,
                state.popup_index,
                state.dismissed_mention_at,
                state.plus_menu_open,
            )
        })
        .unwrap_or((0, 0, 0, 0, None, false));

    FIELD_FONT.with(|font| *font.borrow_mut() = Some(window.text_style().font()));
    let field_max =
        px(FIELD_MAX_HEIGHT).min((window.viewport_size().height * 0.32).max(px(min_height)));
    let scroll = &app.composer_scroll;
    let bounds = scroll.bounds();
    if is_focused && bounds.size.width > px(28.) {
        with_state(|state| {
            let key = (app.draft.clone(), cursor, bounds.size.width, field_max);
            if state.scroll_anchor_key.as_ref() != Some(&key) {
                let row =
                    visual_row_of_cursor(&app.draft, cursor, bounds.size.width - px(28.), window);
                let top = px(10. + row as f32 * FIELD_LINE_HEIGHT);
                let mut offset = scroll.offset();
                let lowest = field_max - top - px(30.);
                let highest = px(10.) - top;
                offset.y = offset.y.clamp(lowest.min(highest), highest).min(px(0.));
                scroll.set_offset(offset);
                state.scroll_anchor_key = Some(key);
            }
        });
    }

    let slash_commands = active_slash_query(&app.draft).map(filter_slash_commands);
    let mention_ctx = if slash_commands.is_none() {
        active_mention_query(&app.draft, cursor)
            .filter(|(at_idx, _)| dismissed_mention_at != Some(*at_idx))
    } else {
        None
    };

    let lines: Vec<&str> = app.draft.split('\n').collect();
    let empty = app.draft.is_empty();

    // Renderiza cada linha como um único run `StyledText` para preservar soft-wrapping
    // sem quebrar `before` / `cursor` / `after` em células flex separadas.
    let mut lines_host = div().flex().flex_col().w_full().min_w_0();
    for (index, line) in lines.iter().enumerate() {
        let row: gpui::AnyElement = if is_focused && index == cursor_line {
            let char_count = line.chars().count();
            let col = cursor_col.min(char_count);
            let display_text = if col >= char_count {
                format!("{line} ")
            } else {
                (*line).to_string()
            };
            let start_byte = byte_index(&display_text, col);
            let end_byte = byte_index(&display_text, col + 1);
            let cursor_style = HighlightStyle {
                color: Some(Hsla::from(p.label_on_color)),
                background_color: Some(Hsla::from(p.state_business_primary)),
                ..Default::default()
            };
            div()
                .w_full()
                .min_w_0()
                .min_h(px(20.))
                .child(StyledText::new(display_text).with_highlights([(start_byte..end_byte, cursor_style)]))
                .into_any_element()
        } else if line.is_empty() {
            div().w_full().min_h(px(20.)).into_any_element()
        } else {
            div()
                .w_full()
                .min_w_0()
                .min_h(px(20.))
                .child((*line).to_string())
                .into_any_element()
        };
        lines_host = lines_host.child(row);
    }

    let placeholder_text = if app.layout.enter_to_send {
        "Escreva uma mensagem, use / para comandos ou @ para arquivos…"
    } else {
        "Escreva uma mensagem (Ctrl+Enter para enviar)…"
    };

    let mut field = div()
        .id("composer-field")
        .w_full()
        .min_w_0()
        .min_h(px(min_height))
        .max_h(field_max)
        .overflow_y_scroll()
        .track_scroll(&app.composer_scroll)
        .px(px(14.))
        .py(px(10.))
        .text_size(px(14.))
        .line_height(px(FIELD_LINE_HEIGHT))
        .text_color(if empty {
            p.label_caption
        } else {
            p.label_primary
        })
        .cursor_text()
        .track_focus(&focus)
        .on_mouse_down(
            MouseButton::Left,
            cx.listener({
                let focus = focus.clone();
                move |app, event: &MouseDownEvent, window, cx| {
                    let bounds = app.composer_scroll.bounds();
                    let origin = bounds.origin
                        + gpui::point(px(14.), px(10.))
                        + app.composer_scroll.offset();
                    let cursor = hit_test_cursor(
                        &app.draft,
                        event.position - origin,
                        (bounds.size.width - px(28.)).max(px(1.)),
                        window,
                    );
                    with_state(|state| state.cursor = cursor);
                    app.model_picker_open = false;
                    app.mode_picker_open = false;
                    app.context_popover_open = false;
                    with_state(|state| state.plus_menu_open = false);
                    window.focus(&focus);
                    cx.notify();
                }
            }),
        )
        .on_key_down(cx.listener(handle_composer_key));

    if empty {
        let mut placeholder = div().flex().items_center().min_h(px(20.));
        if is_focused {
            placeholder = placeholder.child(cursor_block());
        }
        placeholder = placeholder.child(placeholder_text);
        field = field.child(placeholder);
    } else {
        field = field.child(lines_host);
    }

    let context_bar = top_context_bar(app, cx);

    let actions = div()
        .flex()
        .items_center()
        .gap(px(6.))
        .px(px(12.))
        .pt(px(2.))
        .pb(px(10.))
        .child(plus_circle_button(plus_open, cx))
        .child(model_pill(app, cx))
        .child(plan_mode_pill(app.layout.plan_mode, cx))
        .child(char_counter(&app.draft, app.layout.enter_to_send))
        .child(div().flex_1())
        .child(context_meter_pill(app, cx))
        .child(approval_mode_pill(app, cx))
        .child(action_circle_button(can_send, streaming, cx));

    let mut card = div()
        .relative()
        .flex()
        .flex_col()
        .gap(px(2.))
        .rounded(px(CARD_RADIUS))
        .bg(p.specific_input_major)
        .border_1()
        .border_color(if is_focused {
            p.border_selected
        } else {
            p.border_l2
        })
        .shadow(shadow_composer())
        .child(context_bar)
        .child(field)
        .child(actions);

    let center_w = crate::ui::shell::columns(app).center;
    if let Some(commands) = slash_commands {
        if !commands.is_empty() {
            card = card.child(slash_popover(&commands, popup_index, center_w, cx));
        }
    } else if let Some((at_idx, query)) = mention_ctx {
        let candidates = mention_candidates(app, &query);
        card = card.child(mention_popover(at_idx, &candidates, popup_index, center_w, cx));
    } else if plus_open {
        card = card.child(plus_popover(cx));
    } else if app.model_picker_open {
        card = card.child(model_popover(app, cx));
    } else if app.mode_picker_open {
        card = card.child(approval_mode_popover(app, cx));
    } else if app.context_popover_open {
        card = card.child(context_popover(app, cx));
    }

    card
}

fn pending_image_strip(cx: &mut Context<Playground>) -> Option<Div> {
    let (images, preview) =
        with_state(|state| (state.pending_images.clone(), state.image_preview))?;
    if images.is_empty() {
        return None;
    }

    let p = pal();
    let mut strip = div()
        .id("composer-attachments")
        .flex()
        .gap(px(8.))
        .px(px(14.))
        .py(px(6.))
        .overflow_x_scroll();
    let mut overlay = None;
    for (index, item) in images.into_iter().enumerate() {
        if preview == Some(index) {
            overlay = Some(
                div()
                    .absolute()
                    .bottom_full()
                    .left_0()
                    .right_0()
                    .p(px(8.))
                    .child(
                        div()
                            .id("composer-image-preview")
                            .occlude()
                            .rounded(px(12.))
                            .bg(p.surface_floating)
                            .shadow(shadow_popover())
                            .child(
                                img(item.image.clone())
                                    .w_full()
                                    .h(px(240.))
                                    .object_fit(gpui::ObjectFit::Contain),
                            )
                            .child(
                                div()
                                    .id("close-image-preview")
                                    .px(px(12.))
                                    .py(px(6.))
                                    .cursor_pointer()
                                    .text_xs()
                                    .child("Fechar prévia")
                                    .on_click(cx.listener(|_, _, _, cx| {
                                        close_image_preview();
                                        cx.notify();
                                    })),
                            ),
                    ),
            );
        }
        strip = strip.child(
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap(px(4.))
                .rounded(px(8.))
                .bg(p.surface_floating)
                .child(
                    div()
                        .id(("preview-image", index))
                        .cursor_pointer()
                        .hover(|style| style.bg(pal().interactive_bg_hover))
                        .on_click(cx.listener(move |app, _, window, cx| {
                            with_state(|state| {
                                state.image_preview =
                                    (state.image_preview != Some(index)).then_some(index)
                            });
                            window.focus(&app.focus);
                            cx.notify();
                        }))
                        .child(
                            img(item.image)
                                .size(px(36.))
                                .object_fit(gpui::ObjectFit::Cover),
                        ),
                )
                .child(
                    div()
                        .id(("remove-image", index))
                        .px(px(6.))
                        .cursor_pointer()
                        .child("×")
                        .hover(|style| style.bg(pal().interactive_bg_hover))
                        .on_click(cx.listener(move |_, _, _, cx| {
                            with_state(|state| {
                                if index < state.pending_images.len() {
                                    state.pending_images.remove(index);
                                    state.image_preview = None;
                                }
                            });
                            cx.notify();
                        })),
                ),
        );
    }
    Some(
        div()
            .child(strip)
            .children(overlay.map(|item| deferred(item).with_priority(2))),
    )
}

/// Barra superior discreta dentro do card do compositor:
/// `Este computador` · `📁 <projeto>` · `⎇ <branch>`.
fn top_context_bar(app: &Playground, cx: &mut Context<Playground>) -> Div {
    let p = pal();
    let project_name = app.active_project_name();
    let branch = app.active_project_branch();

    div()
        .flex()
        .items_center()
        .gap(px(6.))
        .px(px(14.))
        .pt(px(9.))
        .pb(px(4.))
        .border_b_1()
        .border_color(p.border_l1)
        .text_xs()
        .text_color(p.label_tertiary)
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(4.))
                .text_color(p.label_secondary)
                .child("Este computador")
                .child(icons::icon(IconKind::ChevronDown, 10., p.label_caption)),
        )
        .child(div().text_color(p.label_caption).child("·"))
        .child(
            div()
                .id("composer-ctx-project")
                .cursor_pointer()
                .flex()
                .items_center()
                .gap(px(5.))
                .px(px(6.))
                .py(px(2.))
                .rounded(px(6.))
                .text_color(p.label_secondary)
                .hover(|style| {
                    style
                        .bg(pal().interactive_bg_hover)
                        .text_color(pal().label_primary)
                })
                .on_click(cx.listener(|app, _event, window, cx| {
                    app.open_projects_dialog(window, cx);
                }))
                .child(icons::icon(IconKind::Folder, 12., p.label_secondary))
                .child(project_name)
                .child(icons::icon(IconKind::ChevronDown, 10., p.label_caption)),
        )
        .when_some(branch, |this, branch_name| {
            this.child(div().text_color(p.label_caption).child("·"))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(4.))
                        .font_family("monospace")
                        .text_size(px(11.))
                        .text_color(p.label_tertiary)
                        .child(icons::icon(IconKind::Branch, 11.5, p.label_tertiary))
                        .child(branch_name),
                )
        })
}

/// Botão `+` (28×28) à esquerda da barra de ações.
fn plus_circle_button(open: bool, cx: &mut Context<Playground>) -> gpui::Stateful<gpui::Div> {
    let p = pal();
    crate::ui::widgets::icon_tooltip(
        div()
            .id("composer-plus-btn")
            .flex()
            .items_center()
            .justify_center()
            .size(px(PILL_HEIGHT))
            .rounded(px(8.))
            .bg(if open {
                p.bg_layer_2
            } else {
                p.specific_selector
            })
            .border_1()
            .border_color(if open { p.border_l4 } else { p.border_l2 })
            .cursor_pointer()
            .hover(|style| style.bg(pal().interactive_bg_hover))
            .active(|style| style.bg(pal().interactive_bg_active))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|app, _event, _window, cx| {
                    cx.stop_propagation();
                    if app.consume_popover_guard() {
                        with_state(|state| state.plus_menu_open = false);
                        cx.notify();
                        return;
                    }
                    app.model_picker_open = false;
                    app.mode_picker_open = false;
                    app.context_popover_open = false;
                    with_state(|state| state.plus_menu_open = !state.plus_menu_open);
                    cx.notify();
                }),
            )
            .child(icons::icon(IconKind::Plus, 13.5, p.label_secondary)),
        "composer-plus",
        "Opções do compositor",
        cx,
    )
}

fn plus_menu_row(
    id: &'static str,
    icon: &'static str,
    label: &'static str,
    on_click: impl Fn(&gpui::ClickEvent, &mut Window, &mut gpui::App) + 'static,
) -> gpui::Stateful<gpui::Div> {
    let p = pal();
    div()
        .id(id)
        .cursor_pointer()
        .flex()
        .items_center()
        .gap(px(8.))
        .px(px(10.))
        .py(px(7.))
        .rounded(px(radius::SM))
        .text_size(px(13.))
        .text_color(p.label_primary)
        .hover(|style| style.bg(pal().interactive_bg_hover))
        .active(|style| style.bg(pal().interactive_bg_active))
        .on_click(on_click)
        .child(
            div()
                .w(px(16.))
                .text_color(p.state_business_primary)
                .child(icon),
        )
        .child(label)
}

/// Menu rápido do botão `+`.
fn plus_popover(cx: &mut Context<Playground>) -> gpui::AnyElement {
    let p = pal();

    let mention_row = plus_menu_row(
        "composer-plus-mention",
        "@",
        "Mencionar arquivo ou sessão",
        cx.listener(|app, _event, window, cx| {
            with_state(|state| {
                state.plus_menu_open = false;
                state.dismissed_mention_at = None;
                push_undo(state, &app.draft);
                let needs_space = !app.draft.is_empty() && !app.draft.ends_with([' ', '\n']);
                if needs_space {
                    insert_text(&mut app.draft, &mut state.cursor, " @");
                } else {
                    insert_text(&mut app.draft, &mut state.cursor, "@");
                }
            });
            if !app.workspace_files_loaded && app.host_online {
                app.load_workspace_dir(None, cx);
            }
            app.focus.focus(window);
            cx.notify();
        }),
    );

    let slash_row = plus_menu_row(
        "composer-plus-slash",
        "/",
        "Explorar comandos (/)",
        cx.listener(|app, _event, window, cx| {
            with_state(|state| {
                state.plus_menu_open = false;
                state.popup_index = 0;
                push_undo(state, &app.draft);
                app.draft = "/".to_string();
                state.cursor = 1;
            });
            app.focus.focus(window);
            cx.notify();
        }),
    );

    let files_row = plus_menu_row(
        "composer-plus-files",
        "▤",
        "Abrir navegador de arquivos",
        cx.listener(|app, _event, _window, cx| {
            with_state(|state| state.plus_menu_open = false);
            app.rightbar_tab = RightbarTab::Files;
            app.layout.open_rightbar(RightbarMode::Normal);
            if !app.workspace_files_loaded && app.host_online {
                app.load_workspace_dir(None, cx);
            }
            cx.notify();
        }),
    );

    deferred(
        div()
            .id("composer-plus-popover")
            .absolute()
            .bottom(px(46.))
            .left(px(10.))
            .w(px(260.))
            .p(px(6.))
            .rounded(px(radius::MD))
            .bg(p.surface_floating)
            .border_1()
            .border_color(p.border_l3)
            .shadow(shadow_popover())
            .occlude()
            .on_mouse_down(MouseButton::Left, |_event, _window, cx| {
                cx.stop_propagation();
            })
            .on_mouse_down_out(cx.listener(|app, _event, _window, cx| {
                app.note_popover_dismissed();
                with_state(|state| state.plus_menu_open = false);
                cx.notify();
            }))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .child(mention_row)
                    .child(slash_row)
                    .child(files_row),
            )
            .with_animation(
                "composer-plus-popover-enter",
                Animation::new(DURATION_POPOVER).with_easing(ease_out_emil),
                |element, delta| element.opacity(delta),
            )
            .into_any_element(),
    )
    .into_any_element()
}

/// Pill de alternância do Modo Plano (`PlanModeControl`).
fn plan_mode_pill(active: bool, cx: &mut Context<Playground>) -> gpui::Stateful<gpui::Div> {
    let p = pal();
    div()
        .id("composer-plan-pill")
        .flex()
        .items_center()
        .gap(px(5.))
        .h(px(PILL_HEIGHT))
        .px(px(10.))
        .rounded(px(8.))
        .bg(if active {
            p.accent_wash
        } else {
            p.specific_selector
        })
        .border_1()
        .border_color(if active { p.state_business_primary } else { p.border_l2 })
        .text_size(px(12.))
        .font_weight(gpui::FontWeight::MEDIUM)
        .text_color(if active {
            p.state_business_primary
        } else {
            p.label_secondary
        })
        .cursor_pointer()
        .hover(|style| style.bg(pal().interactive_bg_hover))
        .active(|style| style.bg(pal().interactive_bg_active))
        .on_click(cx.listener(|app, _event, _window, cx| {
            app.layout.toggle_plan_mode();
            cx.notify();
        }))
        .child(icons::icon(
            IconKind::Target,
            13.,
            if active {
                p.state_business_primary
            } else {
                p.label_secondary
            },
        ))
        .child("Plano")
}

/// Popover de comandos slash (`/`).
fn slash_popover(
    commands: &[&'static SlashCommand],
    selected_idx: usize,
    center_w: f32,
    cx: &mut Context<Playground>,
) -> gpui::AnyElement {
    let p = pal();
    let active_idx = selected_idx.min(commands.len().saturating_sub(1));

    let list = div()
        .flex()
        .flex_col()
        .gap(px(2.))
        .children(commands.iter().enumerate().map(|(idx, cmd)| {
            let selected = idx == active_idx;
            let name = cmd.name;
            div()
                .id(SharedString::from(format!("composer-slash-{}", name)))
                .cursor_pointer()
                .flex()
                .items_center()
                .justify_between()
                .gap(px(10.))
                .px(px(10.))
                .py(px(7.))
                .rounded(px(radius::SM))
                .bg(if selected {
                    p.sidebar_nav_item_active
                } else {
                    gpui::Rgba {
                        a: 0.,
                        ..p.surface_floating
                    }
                })
                .hover(|style| style.bg(pal().interactive_bg_hover))
                .on_click(cx.listener(move |app, _event, window, cx| {
                    execute_slash_command(app, name, window, cx);
                }))
                .child(
                    div()
                        .font_family("monospace")
                        .text_size(px(12.))
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_color(p.state_business_primary)
                        .child(format!("/{}", name)),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_size(px(12.))
                        .text_color(p.label_secondary)
                        .child(cmd.description),
                )
        }));

    let max_pop_w = (center_w - 24.0).clamp(240.0, 360.0);
    deferred(
        div()
            .id("composer-slash-popover")
            .absolute()
            .bottom(px(46.))
            .left(px(10.))
            .w(px(max_pop_w))
            .max_h(px(280.))
            .overflow_y_scroll()
            .p(px(6.))
            .rounded(px(radius::MD))
            .bg(p.surface_floating)
            .border_1()
            .border_color(p.border_l3)
            .shadow(shadow_popover())
            .occlude()
            .on_mouse_down(MouseButton::Left, |_event, _window, cx| {
                cx.stop_propagation();
            })
            .child(list)
            .into_any_element(),
    )
    .into_any_element()
}

/// Popover de menções `@` (arquivos do workspace e sessões recentes).
fn mention_popover(
    at_idx: usize,
    candidates: &[MentionCandidate],
    selected_idx: usize,
    center_w: f32,
    cx: &mut Context<Playground>,
) -> gpui::AnyElement {
    let p = pal();
    let body: gpui::AnyElement = if candidates.is_empty() {
        div()
            .px(px(10.))
            .py(px(8.))
            .text_xs()
            .text_color(p.label_caption)
            .child("Nenhum arquivo ou sessão correspondente.")
            .into_any_element()
    } else {
        let active_idx = selected_idx.min(candidates.len().saturating_sub(1));
        div()
            .flex()
            .flex_col()
            .gap(px(2.))
            .children(candidates.iter().enumerate().map(|(idx, item)| {
                let selected = idx == active_idx;
                let target = item.token_target.clone();
                div()
                    .id(SharedString::from(format!("composer-mention-{}", idx)))
                    .cursor_pointer()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .px(px(10.))
                    .py(px(7.))
                    .rounded(px(radius::SM))
                    .bg(if selected {
                        p.sidebar_nav_item_active
                    } else {
                        gpui::Rgba {
                            a: 0.,
                            ..p.surface_floating
                        }
                    })
                    .hover(|style| style.bg(pal().interactive_bg_hover))
                    .on_click(cx.listener(move |app, _event, window, cx| {
                        apply_mention(app, at_idx, &target, window, cx);
                    }))
                    .child(
                        div()
                            .px(px(5.))
                            .py(px(1.))
                            .rounded(px(4.))
                            .bg(p.specific_selector)
                            .font_family("monospace")
                            .text_size(px(10.))
                            .text_color(p.state_business_primary)
                            .child(item.kind),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(px(12.))
                            .text_color(p.label_primary)
                            .child(item.label.clone()),
                    )
                    .child(
                        div()
                            .text_size(px(11.))
                            .text_color(p.label_caption)
                            .child(item.meta.clone()),
                    )
            }))
            .into_any_element()
    };

    let max_pop_w = (center_w - 24.0).clamp(240.0, 380.0);
    deferred(
        div()
            .id("composer-mention-popover")
            .absolute()
            .bottom(px(46.))
            .left(px(10.))
            .w(px(max_pop_w))
            .max_h(px(260.))
            .overflow_y_scroll()
            .p(px(6.))
            .rounded(px(radius::MD))
            .bg(p.surface_floating)
            .border_1()
            .border_color(p.border_l3)
            .shadow(shadow_popover())
            .occlude()
            .on_mouse_down(MouseButton::Left, |_event, _window, cx| {
                cx.stop_propagation();
            })
            .child(body)
            .into_any_element(),
    )
    .into_any_element()
}

fn apply_mention(
    app: &mut Playground,
    at_idx: usize,
    target: &str,
    window: &mut Window,
    cx: &mut Context<Playground>,
) {
    let token = format_mention_token(target);
    with_state(|state| {
        push_undo(state, &app.draft);
        let start = byte_index(&app.draft, at_idx);
        let end = byte_index(&app.draft, state.cursor);
        if start <= end && end <= app.draft.len() {
            app.draft.replace_range(start..end, &token);
            state.cursor = at_idx + token.chars().count();
        }
        state.popup_index = 0;
        state.dismissed_mention_at = None;
        state.last_seen = app.draft.clone();
    });
    app.focus.focus(window);
    cx.notify();
}

fn execute_slash_command(
    app: &mut Playground,
    name: &str,
    window: &mut Window,
    cx: &mut Context<Playground>,
) {
    app.draft.clear();
    with_state(|state| {
        state.cursor = 0;
        state.popup_index = 0;
        state.last_seen.clear();
    });

    match name {
        "model" => {
            app.model_picker_open = true;
        }
        "new" => {
            app.create_session(cx);
        }
        "plan" => {
            app.layout.toggle_plan_mode();
            app.rightbar_tab = RightbarTab::Plan;
            app.layout.open_rightbar(RightbarMode::Normal);
        }
        "files" => {
            app.rightbar_tab = RightbarTab::Files;
            app.layout.open_rightbar(RightbarMode::Normal);
            if !app.workspace_files_loaded && app.host_online {
                app.load_workspace_dir(None, cx);
            }
        }
        "terminal" => {
            app.rightbar_tab = RightbarTab::Terminal;
            app.layout.open_rightbar(RightbarMode::Normal);
        }
        "proxy" => {
            app.navigate_section(Section::Proxy, cx);
            return;
        }
        "settings" => {
            app.navigate_section(Section::Settings, cx);
            return;
        }
        "shortcuts" => {
            app.toggle_shortcuts_dialog(window, cx);
            return;
        }
        "theme" => {
            let next = match mode() {
                ThemeMode::Dark => ThemeMode::Light,
                ThemeMode::Light => ThemeMode::Dark,
            };
            set_mode(next);
            app.notify_toast(
                match next {
                    ThemeMode::Dark => "Tema escuro ativado.",
                    ThemeMode::Light => "Tema claro ativado.",
                },
                cx,
            );
            return;
        }
        "clear" => {}
        _ => {}
    }

    app.focus.focus(window);
    cx.notify();
}

/// Seletor de modelo na barra inferior esquerda (`Orchestrator` ou modelo selecionado).
fn model_pill(app: &Playground, cx: &mut Context<Playground>) -> gpui::Stateful<gpui::Div> {
    let p = pal();
    let label = match app.selected_model.as_deref() {
        Some(model) => model.rsplit('/').next().unwrap_or(model).to_string(),
        None => "Orchestrator".to_string(),
    };
    let open = app.model_picker_open;

    div()
        .id("composer-model-pill")
        .flex()
        .items_center()
        .gap(px(6.))
        .h(px(PILL_HEIGHT))
        .px(px(10.))
        .rounded(px(8.))
        .bg(if open {
            p.bg_layer_2
        } else {
            p.specific_selector
        })
        .border_1()
        .border_color(if open { p.border_l4 } else { p.border_l2 })
        .text_size(px(12.5))
        .font_weight(gpui::FontWeight::MEDIUM)
        .text_color(p.label_primary)
        .cursor_pointer()
        .hover(|style| style.bg(pal().interactive_bg_hover))
        .active(|style| style.bg(pal().interactive_bg_active))
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(|app, _event, _window, cx| {
                cx.stop_propagation();
                with_state(|state| state.plus_menu_open = false);
                app.toggle_model_picker(cx);
            }),
        )
        .child(div().max_w(px(190.)).truncate().child(label))
        .child(icons::icon(IconKind::ChevronDown, 11., p.label_secondary))
}

/// Menu flutuante acima da pill para escolher o modelo diretamente.
fn model_popover(app: &Playground, cx: &mut Context<Playground>) -> gpui::AnyElement {
    let p = pal();
    let current = app.selected_model.as_deref();

    let mut list = div().flex().flex_col().gap(px(2.));
    list = list.child(model_option_row(
        "composer-model-opt-auto",
        "Orchestrator",
        Some("Waiter Inteligente escolhe o melhor modelo por tarefa".to_string()),
        current.is_none(),
        None,
        cx,
    ));

    for model in &app.models {
        let id = model.id.clone();
        let meta = model
            .context_length
            .map(|ctx| format!("{} ctx", crate::ui::widgets::number(ctx)));
        list = list.child(model_option_row(
            SharedString::from(format!("composer-model-opt-{}", id)),
            id.clone(),
            meta,
            current == Some(id.as_str()),
            Some(id),
            cx,
        ));
    }

    let center_w = crate::ui::shell::columns(app).center;
    let pop_left = if center_w < 480.0 { 10.0 } else { 44.0 };
    let pop_w = (center_w - pop_left - 12.0).clamp(240.0, 340.0);
    deferred(
        div()
            .id("composer-model-popover")
            .absolute()
            .bottom(px(46.))
            .left(px(pop_left))
            .w(px(pop_w))
            .max_h(px(280.))
            .overflow_y_scroll()
            .p(px(6.))
            .rounded(px(radius::MD))
            .bg(p.surface_floating)
            .border_1()
            .border_color(p.border_l3)
            .shadow(shadow_popover())
            .occlude()
            .on_mouse_down(MouseButton::Left, |_event, _window, cx| {
                cx.stop_propagation();
            })
            .on_mouse_down_out(cx.listener(|app, _event, _window, cx| {
                if app.model_picker_open {
                    app.note_popover_dismissed();
                    app.model_picker_open = false;
                    cx.notify();
                }
            }))
            .child(list)
            .with_animation(
                "composer-model-popover-enter",
                Animation::new(DURATION_POPOVER).with_easing(ease_out_emil),
                |element, delta| element.opacity(delta),
            )
            .into_any_element(),
    )
    .into_any_element()
}

fn model_option_row(
    element_id: impl Into<SharedString>,
    label: impl Into<SharedString>,
    meta: Option<String>,
    selected: bool,
    value: Option<String>,
    cx: &mut Context<Playground>,
) -> gpui::Stateful<gpui::Div> {
    let p = pal();
    div()
        .id(element_id.into())
        .cursor_pointer()
        .flex()
        .items_center()
        .justify_between()
        .gap(px(8.))
        .px(px(10.))
        .py(px(7.))
        .rounded(px(radius::SM))
        .bg(if selected {
            p.sidebar_nav_item_active
        } else {
            gpui::Rgba {
                a: 0.,
                ..p.surface_floating
            }
        })
        .hover(|style| style.bg(pal().interactive_bg_hover))
        .active(|style| style.bg(pal().interactive_bg_active))
        .on_click(cx.listener(move |app, _event, _window, cx| {
            app.model_picker_open = false;
            app.select_model(value.clone(), cx);
        }))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(1.))
                .child(
                    div()
                        .truncate()
                        .text_size(px(13.))
                        .font_weight(if selected {
                            gpui::FontWeight::SEMIBOLD
                        } else {
                            gpui::FontWeight::MEDIUM
                        })
                        .text_color(if selected {
                            p.label_primary
                        } else {
                            p.label_secondary
                        })
                        .child(label.into()),
                )
                .when_some(meta, |this, meta| {
                    this.child(
                        div()
                            .truncate()
                            .text_size(px(11.))
                            .text_color(p.label_caption)
                            .child(meta),
                    )
                }),
        )
        .when(selected, |this| {
            this.child(
                div()
                    .text_xs()
                    .font_weight(gpui::FontWeight::BOLD)
                    .text_color(p.state_business_primary)
                    .child("✓"),
            )
        })
}

/// Seletor do modo global de aprovação (`Normal` / `Accept Edits` / `Auto Approve (YOLO)`).
fn approval_mode_pill(app: &Playground, cx: &mut Context<Playground>) -> gpui::Stateful<gpui::Div> {
    let p = pal();
    let mode = app.approval_mode;
    let open = app.mode_picker_open;

    let (bg, border, fg, dot_color) = match mode {
        ApprovalMode::Normal => (
            if open {
                p.bg_layer_2
            } else {
                p.specific_selector
            },
            if open { p.border_l4 } else { p.border_l2 },
            p.label_secondary,
            p.label_tertiary,
        ),
        ApprovalMode::AcceptEdits => (
            p.approval_amber_wash,
            alpha_of(p.approval_amber, 0.55),
            p.approval_amber,
            p.approval_amber,
        ),
        ApprovalMode::Yolo => (
            p.state_error_wash,
            alpha_of(p.state_error, 0.55),
            p.state_error,
            p.state_error,
        ),
    };

    div()
        .id("composer-approval-mode-pill")
        .cursor_pointer()
        .flex()
        .items_center()
        .gap(px(6.))
        .h(px(PILL_HEIGHT))
        .px(px(10.))
        .rounded(px(8.))
        .bg(bg)
        .border_1()
        .border_color(border)
        .text_size(px(12.))
        .font_weight(gpui::FontWeight::MEDIUM)
        .text_color(fg)
        .hover(|style| style.bg(pal().interactive_bg_hover))
        .active(|style| style.bg(pal().interactive_bg_active))
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(|app, _event, _window, cx| {
                cx.stop_propagation();
                with_state(|state| state.plus_menu_open = false);
                app.toggle_mode_picker(cx);
            }),
        )
        .child(div().size(px(6.)).rounded_full().bg(dot_color))
        .child(approval_mode_label(mode))
        .child(icons::icon(IconKind::ChevronDown, 10.5, fg))
}

fn approval_mode_popover(app: &Playground, cx: &mut Context<Playground>) -> gpui::AnyElement {
    let p = pal();
    let active_mode = app.approval_mode;
    let modes = [
        ApprovalMode::Normal,
        ApprovalMode::AcceptEdits,
        ApprovalMode::Yolo,
    ];

    let rows = modes.into_iter().map(|mode_opt| {
        let selected = mode_opt == active_mode;
        let accent = match mode_opt {
            ApprovalMode::Normal => p.label_primary,
            ApprovalMode::AcceptEdits => p.approval_amber,
            ApprovalMode::Yolo => p.state_error,
        };
        div()
            .id(SharedString::from(format!(
                "composer-approval-opt-{:?}",
                mode_opt
            )))
            .cursor_pointer()
            .flex()
            .items_start()
            .justify_between()
            .gap(px(8.))
            .px(px(10.))
            .py(px(8.))
            .rounded(px(radius::SM))
            .bg(if selected {
                p.sidebar_nav_item_active
            } else {
                gpui::Rgba {
                    a: 0.,
                    ..p.surface_floating
                }
            })
            .hover(|style| style.bg(pal().interactive_bg_hover))
            .on_click(cx.listener(move |app, _event, _window, cx| {
                app.set_approval_mode(mode_opt, cx);
            }))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .child(
                        div()
                            .text_size(px(12.5))
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .text_color(accent)
                            .child(approval_mode_label(mode_opt)),
                    )
                    .child(
                        div()
                            .text_size(px(11.))
                            .line_height(px(15.))
                            .text_color(p.label_caption)
                            .child(approval_mode_description(mode_opt)),
                    ),
            )
            .when(selected, |this| {
                this.child(
                    div()
                        .text_xs()
                        .font_weight(gpui::FontWeight::BOLD)
                        .text_color(accent)
                        .child("✓"),
                )
            })
    });

    deferred(
        div()
            .id("composer-approval-mode-popover")
            .absolute()
            .bottom(px(46.))
            .right(px(44.))
            .w(px(300.))
            .p(px(6.))
            .rounded(px(radius::MD))
            .bg(p.surface_floating)
            .border_1()
            .border_color(p.border_l3)
            .shadow(shadow_popover())
            .occlude()
            .on_mouse_down(MouseButton::Left, |_event, _window, cx| {
                cx.stop_propagation();
            })
            .on_mouse_down_out(cx.listener(|app, _event, _window, cx| {
                if app.mode_picker_open {
                    app.note_popover_dismissed();
                    app.mode_picker_open = false;
                    cx.notify();
                }
            }))
            .child(div().flex().flex_col().gap(px(2.)).children(rows))
            .with_animation(
                "composer-mode-popover-enter",
                Animation::new(DURATION_POPOVER).with_easing(ease_out_emil),
                |element, delta| element.opacity(delta),
            )
            .into_any_element(),
    )
    .into_any_element()
}

/// Formata contagem de tokens de forma compacta (`850`, `1,4k`, `128k`).
pub fn format_compact_tokens(tokens: usize) -> String {
    if tokens < 1_000 {
        format!("{}", tokens)
    } else if tokens < 10_000 {
        let tenths = (tokens as f64 / 100.0).round() / 10.0;
        format!("{:.1}k", tenths).replace('.', ",")
    } else {
        format!("{}k", (tokens as f64 / 1_000.0).round() as usize)
    }
}

/// Porcentagem ocupada da janela de contexto (limitada a `0..=100`).
pub fn context_usage_pct(used: usize, limit: usize) -> f32 {
    if limit == 0 {
        return 0.0;
    }
    ((used as f32 / limit as f32) * 100.0).clamp(0.0, 100.0)
}

/// Componente default da janela de contexto (`ContextMeter`) na barra do compositor.
fn context_meter_pill(app: &Playground, cx: &mut Context<Playground>) -> gpui::Stateful<gpui::Div> {
    let p = pal();
    let used = app.estimated_context_tokens();
    let limit = app.active_context_limit();
    let pct = context_usage_pct(used, limit);
    let open = app.context_popover_open;

    let label = format!(
        "{}/{} · {}%",
        format_compact_tokens(used),
        format_compact_tokens(limit),
        pct.round() as usize
    );

    div()
        .id("composer-context-meter")
        .cursor_pointer()
        .flex()
        .items_center()
        .gap(px(6.))
        .h(px(PILL_HEIGHT))
        .px(px(9.))
        .rounded(px(8.))
        .bg(if open {
            p.bg_layer_2
        } else {
            p.specific_selector
        })
        .border_1()
        .border_color(if open { p.border_l4 } else { p.border_l2 })
        .hover(|style| style.bg(pal().interactive_bg_hover))
        .active(|style| style.bg(pal().interactive_bg_active))
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(|app, _event, _window, cx| {
                cx.stop_propagation();
                with_state(|state| state.plus_menu_open = false);
                app.toggle_context_popover(cx);
            }),
        )
        .child(
            div()
                .font_family("monospace")
                .text_size(px(11.5))
                .text_color(if pct >= 85.0 {
                    p.state_error
                } else if pct >= 65.0 {
                    p.state_warn
                } else if open {
                    p.label_primary
                } else {
                    p.label_tertiary
                })
                .child(label),
        )
}

/// Popover detalhado de janela de contexto e telemetria da sessão.
fn context_popover(app: &Playground, cx: &mut Context<Playground>) -> gpui::AnyElement {
    let p = pal();
    let used = app.estimated_context_tokens();
    let limit = app.active_context_limit();
    let remaining = limit.saturating_sub(used);
    let pct = context_usage_pct(used, limit);
    let fill_color = if pct >= 85.0 {
        p.state_error
    } else if pct >= 65.0 {
        p.state_warn
    } else {
        p.state_business_primary
    };
    let bar_width = 280.0;
    let fill_width = (bar_width * (pct / 100.0)).clamp(if used > 0 { 4.0 } else { 0.0 }, bar_width);

    let stat_row = |label: &'static str, value: String| {
        div()
            .flex()
            .items_center()
            .justify_between()
            .gap(px(12.))
            .py(px(4.))
            .child(div().text_xs().text_color(p.label_caption).child(label))
            .child(
                div()
                    .font_family("monospace")
                    .text_xs()
                    .font_weight(gpui::FontWeight::MEDIUM)
                    .text_color(p.label_primary)
                    .child(value),
            )
    };

    let mut content = div()
        .flex()
        .flex_col()
        .gap(px(6.))
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .child(
                    div()
                        .text_xs()
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_color(p.label_primary)
                        .child("Janela de contexto"),
                )
                .child(
                    div()
                        .font_family("monospace")
                        .text_xs()
                        .text_color(fill_color)
                        .child(format!("{:.1}%", pct).replace('.', ",")),
                ),
        )
        .child(
            div()
                .w(px(bar_width))
                .h(px(6.))
                .rounded_full()
                .bg(p.bg_layer_3)
                .overflow_hidden()
                .child(
                    div()
                        .h_full()
                        .w(px(fill_width))
                        .rounded_full()
                        .bg(fill_color),
                ),
        )
        .child(div().h(px(1.)).bg(p.border_l1).my(px(2.)))
        .child(stat_row(
            "Tokens estimados",
            crate::ui::widgets::number(used as i64),
        ))
        .child(stat_row(
            "Limite do modelo",
            crate::ui::widgets::number(limit as i64),
        ))
        .child(stat_row(
            "Disponível",
            crate::ui::widgets::number(remaining as i64),
        ))
        .child(stat_row("Modelo ativo", app.active_model_label()))
        .child(stat_row(
            "Mensagens na sessão",
            format!("{}", app.messages.len()),
        ));

    if let Some(last) = &app.last_turn_stats {
        content = content
            .child(div().h(px(1.)).bg(p.border_l1).my(px(2.)))
            .child(stat_row(
                "Último turno",
                crate::ui::conversation::format_turn_stats(last),
            ));
    }

    let center_w = crate::ui::shell::columns(app).center;
    let pop_right = if center_w < 480.0 { 10.0 } else { 48.0 };
    let pop_w = (center_w - pop_right - 12.0).clamp(240.0, 308.0);
    deferred(
        div()
            .id("composer-context-popover")
            .absolute()
            .bottom(px(46.))
            .right(px(pop_right))
            .w(px(pop_w))
            .p(px(14.))
            .rounded(px(radius::MD))
            .bg(p.surface_floating)
            .border_1()
            .border_color(p.border_l3)
            .shadow(shadow_popover())
            .occlude()
            .on_mouse_down(MouseButton::Left, |_event, _window, cx| {
                cx.stop_propagation();
            })
            .on_mouse_down_out(cx.listener(|app, _event, _window, cx| {
                if app.context_popover_open {
                    app.note_popover_dismissed();
                    app.context_popover_open = false;
                    cx.notify();
                }
            }))
            .child(content)
            .with_animation(
                "composer-context-popover-enter",
                Animation::new(DURATION_POPOVER).with_easing(ease_out_emil),
                |element, delta| element.opacity(delta),
            )
            .into_any_element(),
    )
    .into_any_element()
}

/// Dica discreta do atalho ou contador quando o rascunho passa de 200 caracteres.
fn char_counter(draft: &str, enter_to_send: bool) -> gpui::Div {
    let count = draft.chars().count();
    if count > 200 {
        return div()
            .text_xs()
            .text_color(pal().label_caption)
            .child(format!("{} chars", count));
    }
    if count > 0 {
        return div()
            .text_xs()
            .text_color(pal().label_caption)
            .child(if enter_to_send {
                "Enter envia"
            } else {
                "Ctrl+Enter envia"
            });
    }
    div()
}

/// Botão circular claro (`32×32`) com ícone escuro de envio ou interrupção.
fn action_circle_button(
    can_send: bool,
    streaming: bool,
    cx: &mut Context<Playground>,
) -> gpui::Stateful<gpui::Div> {
    let p = pal();
    if streaming {
        return crate::ui::widgets::icon_tooltip(
            div()
                .id("composer-stop")
                .flex()
                .items_center()
                .justify_center()
                .size(px(SEND_SIZE))
                .rounded_full()
                .bg(p.brand_primary)
                .cursor_pointer()
                .hover(|style| style.bg(pal().brand_primary_hover))
                .active(|style| style.opacity(0.82))
                .on_click(cx.listener(|app, _event, _window, cx| app.cancel_generation(cx)))
                .child(icons::icon(IconKind::Stop, 11., p.send_icon)),
            "composer-stop",
            "Interromper resposta",
            cx,
        );
    }

    let mut button = div()
        .id("composer-send")
        .flex()
        .items_center()
        .justify_center()
        .size(px(SEND_SIZE))
        .rounded_full()
        .bg(p.brand_primary)
        .child(icons::icon(IconKind::Send, 13.5, p.send_icon));
    if can_send {
        button = button
            .cursor_pointer()
            .hover(|style| style.bg(pal().brand_primary_hover))
            .active(|style| style.opacity(0.82))
            .on_click(cx.listener(|app, _event, _window, cx| app.send_draft(cx)));
    } else {
        button = button.opacity(0.35);
    }
    crate::ui::widgets::icon_tooltip(button, "composer-send", "Enviar mensagem", cx)
}

/// Bloco do cursor com respiração suave via `with_animation`.
fn cursor_block() -> impl IntoElement {
    div()
        .w(px(2.))
        .h(px(16.))
        .mx(px(0.5))
        .flex_shrink_0()
        .rounded_full()
        .bg(pal().state_business_primary)
        .with_animation(
            "composer-cursor-blink",
            Animation::new(DURATION_CURSOR)
                .repeat()
                .with_easing(ease_out_emil),
            |element, delta| {
                let breath = (delta * std::f32::consts::PI * 2.0).cos() * 0.5 + 0.5;
                element.opacity(0.15 + 0.85 * breath)
            },
        )
}

/// Processa uma tecla no compositor: edição, popups `/` e `@`, undo, histórico, colagem e envio.
fn handle_composer_key(
    app: &mut Playground,
    event: &KeyDownEvent,
    window: &mut Window,
    cx: &mut Context<Playground>,
) {
    let key = event.keystroke.key.as_str();
    let modifiers = event.keystroke.modifiers;
    let accel = modifiers.control || modifiers.platform;
    let shift = modifiers.shift;
    let word_motion = modifiers.control || modifiers.alt;

    let (cursor, popup_index, dismissed_mention_at, plus_open) = with_state(|state| {
        (
            state.cursor,
            state.popup_index,
            state.dismissed_mention_at,
            state.plus_menu_open,
        )
    })
    .unwrap_or((0, 0, None, false));

    // Intercepta navegação e seleção quando o popup de `/` está aberto.
    if let Some(query) = active_slash_query(&app.draft) {
        let matches = filter_slash_commands(query);
        if !matches.is_empty() {
            match key {
                "up" => {
                    with_state(|state| {
                        state.popup_index = if state.popup_index == 0 {
                            matches.len() - 1
                        } else {
                            state.popup_index - 1
                        };
                    });
                    cx.stop_propagation();
                    cx.notify();
                    return;
                }
                "down" => {
                    with_state(|state| {
                        state.popup_index = (state.popup_index + 1) % matches.len();
                    });
                    cx.stop_propagation();
                    cx.notify();
                    return;
                }
                "tab" | "enter" | "return" if !shift => {
                    let chosen = matches[popup_index.min(matches.len() - 1)].name;
                    execute_slash_command(app, chosen, window, cx);
                    cx.stop_propagation();
                    return;
                }
                "escape" => {
                    app.draft.clear();
                    with_state(|state| {
                        state.cursor = 0;
                        state.popup_index = 0;
                    });
                    cx.stop_propagation();
                    cx.notify();
                    return;
                }
                _ => {}
            }
        }
    }

    // Intercepta navegação e seleção quando o popup de `@` está aberto.
    if let Some((at_idx, query)) = active_mention_query(&app.draft, cursor)
        && dismissed_mention_at != Some(at_idx)
    {
        let candidates = mention_candidates(app, &query);
        match key {
            "up" if !candidates.is_empty() => {
                with_state(|state| {
                    state.popup_index = if state.popup_index == 0 {
                        candidates.len() - 1
                    } else {
                        state.popup_index - 1
                    };
                });
                cx.stop_propagation();
                cx.notify();
                return;
            }
            "down" if !candidates.is_empty() => {
                with_state(|state| {
                    state.popup_index = (state.popup_index + 1) % candidates.len();
                });
                cx.stop_propagation();
                cx.notify();
                return;
            }
            "tab" | "enter" | "return" if !candidates.is_empty() && !shift => {
                let target = candidates[popup_index.min(candidates.len() - 1)]
                    .token_target
                    .clone();
                apply_mention(app, at_idx, &target, window, cx);
                cx.stop_propagation();
                return;
            }
            "escape" => {
                with_state(|state| {
                    state.dismissed_mention_at = Some(at_idx);
                    state.popup_index = 0;
                });
                cx.stop_propagation();
                cx.notify();
                return;
            }
            _ => {}
        }
    }

    // Envio / quebra de linha respeitando `app.layout.enter_to_send`.
    match key {
        "enter" | "return" => {
            let should_send = if app.layout.enter_to_send {
                !shift
            } else {
                accel
            };
            if should_send {
                if !app.sending && (can_send_draft(false, &app.draft) || has_pending_images()) {
                    with_state(|state| {
                        push_history(state, &app.draft);
                        state.cursor = 0;
                        state.history_pos = None;
                        state.last_seen.clear();
                        state.undo_stack.clear();
                    });
                    app.send_draft(cx);
                }
            } else {
                with_state(|state| {
                    push_undo(state, &app.draft);
                    insert_text(&mut app.draft, &mut state.cursor, "\n");
                });
                cx.notify();
            }
            cx.stop_propagation();
            return;
        }
        "escape" => {
            if close_image_preview() {
                cx.notify();
            } else if app.sidebar_menu.take().is_some() {
                cx.notify();
            } else if plus_open {
                with_state(|state| state.plus_menu_open = false);
                cx.notify();
            } else if app.mode_picker_open {
                app.mode_picker_open = false;
                cx.notify();
            } else if app.model_picker_open {
                app.model_picker_open = false;
                cx.notify();
            } else {
                window.blur();
                with_state(|state| state.history_pos = None);
            }
            cx.stop_propagation();
            return;
        }
        _ => {}
    }

    // Desfazer: Ctrl/Cmd+Z.
    if key == "z" && accel && !shift {
        let undone = with_state(|state| pop_undo(state, &mut app.draft)).unwrap_or(false);
        if undone {
            cx.stop_propagation();
            cx.notify();
        }
        return;
    }

    // Copiar rascunho: Ctrl/Cmd+C.
    if key == "c" && accel && !app.draft.is_empty() {
        cx.write_to_clipboard(ClipboardItem::new_string(app.draft.clone()));
        app.notify_toast("Rascunho copiado.", cx);
        cx.stop_propagation();
        return;
    }

    // Colagem: Ctrl+V ou Shift+Insert.
    let paste = (key == "v" && accel) || (key == "insert" && shift);
    if paste {
        let clipboard = cx.read_from_clipboard();
        let text = clipboard.as_ref().and_then(|item| item.text());
        // Imagem na área de transferência vira anexo pendente (fila acima do input).
        let image_entry = clipboard.as_ref().and_then(|item| {
            item.entries().iter().find_map(|entry| match entry {
                ClipboardEntry::Image(image) => Some(image.clone()),
                ClipboardEntry::String(_) => None,
            })
        });
        if let Some(image) = image_entry {
            enqueue_pasted_image(app, image, cx);
        }
        with_state(|state| {
            if let Some(text) = text {
                push_undo(state, &app.draft);
                insert_text(&mut app.draft, &mut state.cursor, &text);
            }
        });
        state_history_pos_reset_if_edited(&app.draft);
        app.composer_scroll.scroll_to_bottom();
        cx.stop_propagation();
        cx.notify();
        return;
    }

    let mut handled = true;
    let mut trigger_workspace_fetch = false;
    with_state(|state| {
        state.plus_menu_open = false;
        match key {
            "backspace" => {
                if !app.draft.is_empty() && state.cursor > 0 {
                    push_undo(state, &app.draft);
                }
                if word_motion {
                    remove_word_before(&mut app.draft, &mut state.cursor);
                } else {
                    remove_char(&mut app.draft, &mut state.cursor, true);
                }
                state.popup_index = 0;
            }
            "delete" => {
                if state.cursor < app.draft.chars().count() {
                    push_undo(state, &app.draft);
                }
                remove_char(&mut app.draft, &mut state.cursor, false);
                state.popup_index = 0;
            }
            "left" => {
                state.cursor = if word_motion {
                    word_start(&app.draft, state.cursor)
                } else {
                    state.cursor.saturating_sub(1)
                };
            }
            "right" => {
                let len = app.draft.chars().count();
                state.cursor = if word_motion {
                    word_end(&app.draft, state.cursor)
                } else {
                    (state.cursor + 1).min(len)
                };
            }
            "up" => {
                if app.draft.is_empty() || state.history_pos.is_some() {
                    history_step(state, &mut app.draft, true);
                } else if let Some(next_cursor) =
                    move_cursor_vertical(&app.draft, state.cursor, true)
                {
                    state.cursor = next_cursor;
                } else {
                    state.cursor = 0;
                }
            }
            "down" => {
                if app.draft.is_empty() || state.history_pos.is_some() {
                    history_step(state, &mut app.draft, false);
                } else if let Some(next_cursor) =
                    move_cursor_vertical(&app.draft, state.cursor, false)
                {
                    state.cursor = next_cursor;
                } else {
                    state.cursor = app.draft.chars().count();
                }
            }
            "home" => state.cursor = 0,
            "end" => state.cursor = app.draft.chars().count(),
            "a" if accel => {
                if !app.draft.is_empty() {
                    push_undo(state, &app.draft);
                    app.draft.clear();
                    state.cursor = 0;
                    state.history_pos = None;
                }
            }
            _ => {
                handled = false;
            }
        }
    });

    if !handled {
        match key_to_char(event) {
            Some(character) => {
                if character == '@' && !app.workspace_files_loaded && app.host_online {
                    trigger_workspace_fetch = true;
                }
                with_state(|state| {
                    push_undo(state, &app.draft);
                    insert_text(&mut app.draft, &mut state.cursor, &character.to_string());
                    state.popup_index = 0;
                    if character.is_whitespace() {
                        state.dismissed_mention_at = None;
                    }
                });
            }
            None => return,
        }
    }

    if trigger_workspace_fetch {
        app.load_workspace_dir(None, cx);
    }

    state_history_pos_reset_if_edited(&app.draft);
    cx.stop_propagation();
    cx.notify();
}

/// Sai do modo de navegação de histórico quando o draft muda por edição.
fn state_history_pos_reset_if_edited(draft: &str) {
    with_state(|state| {
        let navigating = state.history_pos.is_some();
        let matches_history = state
            .history_pos
            .and_then(|pos| state.history.get(pos))
            .map(|entry| entry == draft)
            .unwrap_or(false);
        if navigating && !matches_history {
            state.history_pos = None;
        }
        state.last_seen = draft.to_string();
    });
}

/// Rótulo usado pelo rodapé para indicar o modo de foco do compositor.
pub fn focus_label(handle: &FocusHandle, window: &mut Window) -> &'static str {
    if handle.is_focused(window) {
        "compositor em foco"
    } else {
        "compositor inativo"
    }
}

/// Traduz um evento de teclado do compositor para texto.
pub fn key_to_char(event: &KeyDownEvent) -> Option<char> {
    let raw = event.keystroke.key_char.as_ref()?;
    let mut chars = raw.chars();
    let first = chars.next()?;
    if chars.next().is_some() {
        return None;
    }
    if first == '\r' || first == '\n' {
        return None;
    }
    if first.is_control() {
        return None;
    }
    Some(first)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn byte_index_maps_chars_to_bytes() {
        assert_eq!(byte_index("abc", 1), 1);
        assert_eq!(byte_index("áéí", 1), 2);
        assert_eq!(byte_index("abc", 9), 3);
    }

    #[test]
    fn insert_text_normalizes_line_breaks() {
        let mut draft = String::from("ab");
        let mut cursor = 1;
        insert_text(&mut draft, &mut cursor, "x\r\ny");
        assert_eq!(draft, "ax\nyb");
        assert_eq!(cursor, 4);
    }

    #[test]
    fn remove_char_edits_around_cursor() {
        let mut draft = String::from("abc");
        let mut cursor = 1;
        remove_char(&mut draft, &mut cursor, true);
        assert_eq!(draft, "bc");
        assert_eq!(cursor, 0);
        remove_char(&mut draft, &mut cursor, true);
        assert_eq!(draft, "bc");
        remove_char(&mut draft, &mut cursor, false);
        assert_eq!(draft, "c");
    }

    #[test]
    fn remove_word_before_deletes_the_previous_word() {
        let mut draft = String::from("olá mundo novo");
        let mut cursor = draft.chars().count();
        remove_word_before(&mut draft, &mut cursor);
        assert_eq!(draft, "olá mundo ");
        assert_eq!(cursor, 10);
    }

    #[test]
    fn undo_restores_previous_draft_and_cursor() {
        let mut state = ComposerState::default();
        let mut draft = String::from("texto inicial");
        state.cursor = 5;
        push_undo(&mut state, &draft);
        draft.clear();
        state.cursor = 0;

        assert!(pop_undo(&mut state, &mut draft));
        assert_eq!(draft, "texto inicial");
        assert_eq!(state.cursor, 5);
        assert!(!pop_undo(&mut state, &mut draft));
    }

    #[test]
    fn word_motion_skips_whitespace() {
        assert_eq!(word_start("foo bar  baz", 12), 9);
        assert_eq!(word_end("foo bar  baz", 0), 3);
    }

    #[test]
    fn cursor_line_col_tracks_newlines() {
        assert_eq!(cursor_line_col("ab\ncd", 4), (1, 1));
        assert_eq!(cursor_line_col("ab\ncd", 2), (0, 2));
    }

    #[test]
    fn move_cursor_vertical_navigates_multiline_drafts() {
        let draft = "linha longa\na\nultima";
        assert_eq!(move_cursor_vertical(draft, 5, false), Some(13));
        assert_eq!(move_cursor_vertical(draft, 17, true), Some(13));
        assert_eq!(move_cursor_vertical(draft, 2, true), None);
        assert_eq!(move_cursor_vertical(draft, 17, false), None);
    }

    #[test]
    fn pasted_image_uses_the_host_attachment_contract() {
        let pending = PendingImage {
            image: Arc::new(Image::from_bytes(
                ImageFormat::Png,
                vec![0x89, 0x50, 0x4e, 0x47],
            )),
            label: "imagem-1.png".to_string(),
        };
        let payload = serde_json::json!({"text": "", "attachments": [pending.attachment()]});
        let request: novidia_host::SendMessageRequest = serde_json::from_value(payload).unwrap();
        assert_eq!(request.attachments[0].name, "imagem-1.png");
        assert_eq!(request.attachments[0].content.as_deref(), Some("iVBORw=="));
        assert!(request.attachments[0].path.is_none());
    }

    #[test]
    fn can_send_draft_checks_non_empty_and_not_sending() {
        assert!(!can_send_draft(false, ""));
        assert!(!can_send_draft(false, "   \n "));
        assert!(!can_send_draft(true, "oi"));
        assert!(can_send_draft(false, "oi"));
    }

    #[test]
    fn history_steps_through_sent_drafts() {
        let mut state = ComposerState::default();
        push_history(&mut state, "primeira");
        push_history(&mut state, "segunda");
        let mut draft = String::new();
        let cursor = 0;
        history_step(&mut state, &mut draft, true);
        assert_eq!(draft, "segunda");
        history_step(&mut state, &mut draft, true);
        assert_eq!(draft, "primeira");
        history_step(&mut state, &mut draft, false);
        assert_eq!(draft, "segunda");
        history_step(&mut state, &mut draft, false);
        assert!(draft.is_empty());
        assert_eq!(cursor, 0);
    }

    #[test]
    fn active_mention_query_detects_at_tokens_and_ignores_emails() {
        assert_eq!(active_mention_query("@", 1), Some((0, String::new())));
        assert_eq!(
            active_mention_query("veja @src/main", 14),
            Some((5, "src/main".to_string()))
        );
        assert_eq!(active_mention_query("user@domain.com", 15), None);
        assert_eq!(active_mention_query("@a b", 4), None);
    }

    #[test]
    fn filter_slash_commands_matches_prefixes_and_descriptions() {
        assert_eq!(filter_slash_commands("").len(), SLASH_COMMANDS.len());
        let exact = filter_slash_commands("model");
        assert_eq!(exact.len(), 1);
        assert_eq!(exact[0].name, "model");
        let desc_matches = filter_slash_commands("modo");
        assert!(desc_matches.iter().any(|cmd| cmd.name == "plan"));
        assert!(filter_slash_commands("inexistente").is_empty());
    }

    #[test]
    fn format_mention_token_quotes_paths_with_spaces() {
        assert_eq!(format_mention_token("src/app.rs"), "@src/app.rs ");
        assert_eq!(
            format_mention_token("docs/meu arquivo.md"),
            "@\"docs/meu arquivo.md\" "
        );
    }

    #[test]
    fn context_meter_helpers_format_tokens_and_percentage() {
        assert_eq!(format_compact_tokens(420), "420");
        assert_eq!(format_compact_tokens(1450), "1,5k");
        assert_eq!(format_compact_tokens(128_000), "128k");
        assert!((context_usage_pct(64_000, 128_000) - 50.0).abs() < 0.01);
        assert_eq!(context_usage_pct(10, 0), 0.0);
    }
}
