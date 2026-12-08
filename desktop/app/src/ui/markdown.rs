//! Renderizador nativo de Markdown e blocos de raciocínio (`<think>`) para a timeline.
//!
//! Suporta headings (`H1`..`H4`), blocos de código com barra de linguagem e
//! botão de cópia, realce de linhas `+`/`-` em fences `diff`, citações, listas
//! ordenadas/não-ordenadas, divisores horizontais e estilos inline (`code`,
//! `**negrito**`, `*itálico*`, `~~tachado~~`, `[link](url)`).

use std::collections::HashMap;
use std::ops::Range;
use std::sync::{Mutex, OnceLock};

use gpui::prelude::*;
use gpui::{
    ClipboardItem, Context, Div, ElementId, FontStyle, FontWeight, HighlightStyle, Hsla,
    SharedString, StatefulInteractiveElement, StrikethroughStyle, StyledText, UnderlineStyle, div,
    px,
};

use crate::app::Playground;
use crate::theme::{Palette, palette, radius, type_size};

/// Resultado da separação entre bloco de raciocínio e corpo final.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SplitContent {
    pub reasoning: Option<String>,
    pub reasoning_open: bool,
    pub body: String,
}

/// Bloco estrutural extraído do Markdown.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MarkdownBlock {
    Heading { level: u8, text: String },
    CodeBlock { lang: String, code: String },
    Blockquote(Vec<String>),
    List { ordered: bool, items: Vec<String> },
    Divider,
    Paragraph(String),
}

fn expanded_reasoning() -> &'static Mutex<HashMap<String, bool>> {
    static EXPANDED: OnceLock<Mutex<HashMap<String, bool>>> = OnceLock::new();
    EXPANDED.get_or_init(|| Mutex::new(HashMap::new()))
}

fn is_reasoning_expanded(key: &str, default_open: bool) -> bool {
    expanded_reasoning()
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .get(key)
        .copied()
        .unwrap_or(default_open)
}

fn toggle_reasoning_expanded(key: &str, default_open: bool) -> bool {
    let mut map = expanded_reasoning()
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    let next = !map.get(key).copied().unwrap_or(default_open);
    map.insert(key.to_string(), next);
    next
}

/// Extrai blocos `<think>...</think>` (inclusive bloco aberto durante streaming).
pub fn split_reasoning(raw: &str) -> SplitContent {
    let mut remaining = raw;
    let mut thoughts = Vec::new();
    let mut body = String::new();
    let mut open = false;

    while let Some(start) = remaining.find("<think>") {
        body.push_str(&remaining[..start]);
        let after_start = &remaining[start + "<think>".len()..];
        if let Some(end) = after_start.find("</think>") {
            let chunk = after_start[..end].trim();
            if !chunk.is_empty() {
                thoughts.push(chunk.to_string());
            }
            remaining = &after_start[end + "</think>".len()..];
        } else {
            let chunk = after_start.trim();
            if !chunk.is_empty() {
                thoughts.push(chunk.to_string());
            }
            open = true;
            remaining = "";
            break;
        }
    }
    body.push_str(remaining);

    let reasoning = if thoughts.is_empty() {
        None
    } else {
        Some(thoughts.join("\n\n"))
    };

    SplitContent {
        reasoning,
        reasoning_open: open,
        body: body.trim().to_string(),
    }
}

/// Analisa Markdown em blocos estruturais, tolerando fences ainda abertos em streaming.
pub fn parse_blocks(input: &str) -> Vec<MarkdownBlock> {
    let lines: Vec<&str> = input.lines().collect();
    let mut blocks = Vec::new();
    let mut index = 0;

    while index < lines.len() {
        let line = lines[index];
        let trimmed = line.trim();

        if trimmed.is_empty() {
            index += 1;
            continue;
        }

        // Fence de código ```lang
        if let Some(rest) = trimmed.strip_prefix("```") {
            let lang = rest.trim().to_string();
            index += 1;
            let mut code_lines = Vec::new();
            while index < lines.len() {
                if lines[index].trim().starts_with("```") {
                    index += 1;
                    break;
                }
                code_lines.push(lines[index]);
                index += 1;
            }
            blocks.push(MarkdownBlock::CodeBlock {
                lang,
                code: code_lines.join("\n"),
            });
            continue;
        }

        // Divisor horizontal
        if is_divider(trimmed) {
            blocks.push(MarkdownBlock::Divider);
            index += 1;
            continue;
        }

        // Heading # .. ####
        if let Some((level, text)) = parse_heading(trimmed) {
            blocks.push(MarkdownBlock::Heading {
                level,
                text: text.to_string(),
            });
            index += 1;
            continue;
        }

        // Citação >
        if trimmed.starts_with('>') {
            let mut quote_lines = Vec::new();
            while index < lines.len() {
                let q = lines[index].trim();
                if let Some(rest) = q.strip_prefix('>') {
                    quote_lines.push(rest.trim_start().to_string());
                    index += 1;
                } else {
                    break;
                }
            }
            blocks.push(MarkdownBlock::Blockquote(quote_lines));
            continue;
        }

        // Lista não-ordenada ou ordenada
        if let Some((ordered, first_item)) = parse_list_item(trimmed) {
            let mut items = vec![first_item.to_string()];
            index += 1;
            while index < lines.len() {
                let next_trimmed = lines[index].trim();
                if let Some((next_ordered, item)) = parse_list_item(next_trimmed)
                    && next_ordered == ordered
                {
                    items.push(item.to_string());
                    index += 1;
                } else {
                    break;
                }
            }
            blocks.push(MarkdownBlock::List { ordered, items });
            continue;
        }

        // Parágrafo agrupando linhas contíguas comuns
        let mut paragraph = Vec::new();
        while index < lines.len() {
            let current = lines[index];
            let current_trimmed = current.trim();
            if current_trimmed.is_empty()
                || current_trimmed.starts_with("```")
                || is_divider(current_trimmed)
                || parse_heading(current_trimmed).is_some()
                || current_trimmed.starts_with('>')
                || parse_list_item(current_trimmed).is_some()
            {
                break;
            }
            paragraph.push(current_trimmed);
            index += 1;
        }
        if !paragraph.is_empty() {
            blocks.push(MarkdownBlock::Paragraph(paragraph.join(" ")));
        }
    }

    blocks
}

fn is_divider(trimmed: &str) -> bool {
    if trimmed.len() < 3 {
        return false;
    }
    let chars: Vec<char> = trimmed.chars().filter(|c| !c.is_whitespace()).collect();
    if chars.len() < 3 {
        return false;
    }
    let first = chars[0];
    matches!(first, '-' | '*' | '_') && chars.iter().all(|c| *c == first)
}

fn parse_heading(trimmed: &str) -> Option<(u8, &str)> {
    let hashes = trimmed.bytes().take_while(|b| *b == b'#').count();
    if !(1..=6).contains(&hashes) {
        return None;
    }
    let rest = trimmed[hashes..].strip_prefix(' ')?;
    let text = rest.trim();
    if text.is_empty() {
        return None;
    }
    Some((hashes.min(4) as u8, text))
}

fn parse_list_item(trimmed: &str) -> Option<(bool, &str)> {
    for prefix in ["- ", "* ", "+ "] {
        if let Some(rest) = trimmed.strip_prefix(prefix) {
            return Some((false, rest.trim()));
        }
    }
    let digits = trimmed.bytes().take_while(|b| b.is_ascii_digit()).count();
    if digits > 0 {
        let rest = &trimmed[digits..];
        if let Some(item) = rest.strip_prefix(". ").or_else(|| rest.strip_prefix(") ")) {
            return Some((true, item.trim()));
        }
    }
    None
}

fn looks_like_file_path(token: &str) -> bool {
    let trimmed = token.trim();
    if trimmed.is_empty() || trimmed.contains(' ') || trimmed.contains('\n') {
        return false;
    }
    if trimmed.contains('/') && !trimmed.starts_with("http://") && !trimmed.starts_with("https://") {
        return true;
    }
    const EXTS: &[&str] = &[
        ".rs", ".ts", ".tsx", ".js", ".jsx", ".json", ".toml", ".md", ".yaml", ".yml", ".css",
        ".html", ".py", ".go", ".sh", ".sql",
    ];
    EXTS.iter().any(|ext| trimmed.ends_with(ext))
}

/// Analisa marcações inline (`code`, `**negrito**`, `*itálico*`, `~~tachado~~`, `[link](url)`),
/// devolvendo o texto limpo e faixas estritamente crescentes e não sobrepostas.
pub fn parse_inline(input: &str, p: &Palette) -> (String, Vec<(Range<usize>, HighlightStyle)>) {
    let mut plain = String::with_capacity(input.len());
    let mut highlights: Vec<(Range<usize>, HighlightStyle)> = Vec::new();
    let mut rest = input;

    while !rest.is_empty() {
        // Código inline ou pill de arquivo: `...`
        if let Some(after) = rest.strip_prefix('`')
            && let Some(end) = after.find('`')
            && end > 0
        {
            let content = &after[..end];
            let start = plain.len();
            plain.push_str(content);
            let finish = plain.len();
            let is_file = looks_like_file_path(content);
            highlights.push((
                start..finish,
                HighlightStyle {
                    color: Some(Hsla::from(if is_file {
                        p.state_business_primary
                    } else {
                        p.label_primary
                    })),
                    background_color: Some(Hsla::from(if is_file {
                        p.accent_wash
                    } else {
                        p.code_inline_bg
                    })),
                    ..Default::default()
                },
            ));
            rest = &after[end + 1..];
            continue;
        }

        // Link: [label](url)
        if let Some(after) = rest.strip_prefix('[')
            && let Some(close_bracket) = after.find("](")
            && close_bracket > 0
            && let Some(close_paren) = after[close_bracket + 2..].find(')')
        {
            let label = &after[..close_bracket];
            let start = plain.len();
            plain.push_str(label);
            let finish = plain.len();
            highlights.push((
                start..finish,
                HighlightStyle {
                    color: Some(Hsla::from(p.state_business_primary)),
                    underline: Some(UnderlineStyle {
                        thickness: px(1.),
                        color: None,
                        wavy: false,
                    }),
                    ..Default::default()
                },
            ));
            rest = &after[close_bracket + 2 + close_paren + 1..];
            continue;
        }

        // Negrito: **...** ou __...__
        if let Some((delim, after)) = rest
            .strip_prefix("**")
            .map(|s| ("**", s))
            .or_else(|| rest.strip_prefix("__").map(|s| ("__", s)))
            && let Some(end) = after.find(delim)
            && end > 0
        {
            let content = &after[..end];
            let start = plain.len();
            plain.push_str(content);
            let finish = plain.len();
            highlights.push((
                start..finish,
                HighlightStyle {
                    font_weight: Some(FontWeight::SEMIBOLD),
                    ..Default::default()
                },
            ));
            rest = &after[end + delim.len()..];
            continue;
        }

        // Tachado: ~~...~~
        if let Some(after) = rest.strip_prefix("~~")
            && let Some(end) = after.find("~~")
            && end > 0
        {
            let content = &after[..end];
            let start = plain.len();
            plain.push_str(content);
            let finish = plain.len();
            highlights.push((
                start..finish,
                HighlightStyle {
                    strikethrough: Some(StrikethroughStyle {
                        thickness: px(1.),
                        color: None,
                    }),
                    ..Default::default()
                },
            ));
            rest = &after[end + 2..];
            continue;
        }

        // Itálico: *...*
        if let Some(after) = rest.strip_prefix('*')
            && !after.starts_with('*')
            && !after.starts_with(' ')
            && let Some(end) = after.find('*')
            && end > 0
        {
            let content = &after[..end];
            let start = plain.len();
            plain.push_str(content);
            let finish = plain.len();
            highlights.push((
                start..finish,
                HighlightStyle {
                    font_style: Some(FontStyle::Italic),
                    ..Default::default()
                },
            ));
            rest = &after[end + 1..];
            continue;
        }

        // Avança um caractere UTF-8 literal.
        let mut chars = rest.chars();
        if let Some(ch) = chars.next() {
            plain.push(ch);
            rest = chars.as_str();
        }
    }

    (plain, highlights)
}

fn inline_element(text: &str, p: &Palette) -> gpui::AnyElement {
    let (plain, highlights) = parse_inline(text, p);
    if highlights.is_empty() {
        div().w_full().min_w_0().child(plain).into_any_element()
    } else {
        StyledText::new(plain)
            .with_highlights(highlights)
            .into_any_element()
    }
}

/// Renderiza um bloco de Markdown completo (com suporte opcional a `<think>...</think>`).
pub fn render(
    scope_key: &str,
    text: &str,
    streaming: bool,
    verbose: bool,
    cx: &mut Context<Playground>,
) -> Div {
    let p = palette();
    let split = split_reasoning(text);
    let mut root = div().flex().flex_col().w_full().min_w_0().gap(px(10.));

    if let Some(reasoning) = split.reasoning {
        root = root.child(reasoning_row(
            scope_key,
            &reasoning,
            streaming && split.reasoning_open,
            verbose,
            cx,
        ));
    }

    if !split.body.is_empty() {
        let blocks = parse_blocks(&split.body);
        for (idx, block) in blocks.into_iter().enumerate() {
            root = root.child(render_block(scope_key, idx, block, p, cx));
        }
    }

    root
}

fn reasoning_row(
    scope_key: &str,
    reasoning: &str,
    thinking_now: bool,
    verbose: bool,
    cx: &mut Context<Playground>,
) -> Div {
    let p = palette();
    let key = format!("{}::reasoning", scope_key);
    let default_open = thinking_now || verbose;
    let expanded = is_reasoning_expanded(&key, default_open);
    let toggle_key = key.clone();

    let mut container = div().flex().flex_col().w_full().min_w_0().gap(px(6.));
    let header = div()
        .id(ElementId::from(SharedString::from(format!(
            "reasoning-toggle-{}",
            scope_key
        ))))
        .cursor_pointer()
        .flex()
        .items_center()
        .gap(px(6.))
        .h(px(24.))
        .px(px(6.))
        .rounded(px(radius::SM))
        .hover(|style| style.bg(palette().interactive_bg_hover))
        .active(|style| style.bg(palette().interactive_bg_active))
        .on_click(cx.listener(move |_app, _event, _window, cx| {
            toggle_reasoning_expanded(&toggle_key, default_open);
            cx.notify();
        }))
        .child(
            div()
                .text_size(px(11.))
                .text_color(p.label_caption)
                .child(if expanded { "▾" } else { "▸" }),
        )
        .child(
            div()
                .text_size(px(13.))
                .font_weight(FontWeight::MEDIUM)
                .text_color(if thinking_now {
                    p.state_business_primary
                } else {
                    p.label_tertiary
                })
                .child(if thinking_now {
                    "Pensando…"
                } else {
                    "Raciocínio"
                }),
        );
    container = container.child(header);

    if expanded {
        container = container.child(
            div()
                .pl(px(12.))
                .ml(px(6.))
                .border_l_2()
                .border_color(p.border_l3)
                .text_size(px(type_size::SECONDARY))
                .line_height(px(20.))
                .text_color(p.label_secondary)
                .child(reasoning.to_string()),
        );
    }

    container
}

fn render_block(
    scope_key: &str,
    index: usize,
    block: MarkdownBlock,
    p: &Palette,
    cx: &mut Context<Playground>,
) -> gpui::AnyElement {
    match block {
        MarkdownBlock::Heading { level, text } => {
            let (size, line, weight) = match level {
                1 => (type_size::H1, 30.0, FontWeight::BOLD),
                2 => (type_size::H2, 28.0, FontWeight::SEMIBOLD),
                3 => (type_size::H3, 26.0, FontWeight::SEMIBOLD),
                _ => (type_size::H4, 24.0, FontWeight::SEMIBOLD),
            };
            div()
                .w_full()
                .min_w_0()
                .pt(px(4.))
                .text_size(px(size))
                .line_height(px(line))
                .font_weight(weight)
                .text_color(p.label_primary)
                .child(inline_element(&text, p))
                .into_any_element()
        }
        MarkdownBlock::CodeBlock { lang, code } => {
            render_code_block(scope_key, index, &lang, &code, p, cx).into_any_element()
        }
        MarkdownBlock::Blockquote(lines) => div()
            .w_full()
            .min_w_0()
            .pl(px(12.))
            .border_l_2()
            .border_color(p.border_selected)
            .flex()
            .flex_col()
            .gap(px(4.))
            .text_size(px(type_size::BODY))
            .line_height(px(22.))
            .text_color(p.label_secondary)
            .children(
                lines
                    .into_iter()
                    .map(|line| div().w_full().min_w_0().child(inline_element(&line, p))),
            )
            .into_any_element(),
        MarkdownBlock::List { ordered, items } => div()
            .flex()
            .flex_col()
            .w_full()
            .min_w_0()
            .gap(px(4.))
            .children(items.into_iter().enumerate().map(|(item_idx, item)| {
                let marker = if ordered {
                    format!("{}.", item_idx + 1)
                } else {
                    "•".to_string()
                };
                div()
                    .flex()
                    .items_start()
                    .w_full()
                    .min_w_0()
                    .gap(px(6.))
                    .child(
                        div()
                            .w(px(18.))
                            .flex_none()
                            .text_size(px(type_size::BODY))
                            .line_height(px(24.))
                            .text_color(p.label_tertiary)
                            .child(marker),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_size(px(type_size::BODY))
                            .line_height(px(24.))
                            .text_color(p.label_primary)
                            .child(inline_element(&item, p)),
                    )
            }))
            .into_any_element(),
        MarkdownBlock::Divider => div()
            .w_full()
            .h(px(1.))
            .my(px(4.))
            .bg(p.border_l2)
            .into_any_element(),
        MarkdownBlock::Paragraph(text) => div()
            .w_full()
            .min_w_0()
            .text_size(px(type_size::BODY))
            .line_height(px(24.))
            .text_color(p.label_primary)
            .child(inline_element(&text, p))
            .into_any_element(),
    }
}

fn render_code_block(
    scope_key: &str,
    index: usize,
    lang: &str,
    code: &str,
    p: &Palette,
    cx: &mut Context<Playground>,
) -> Div {
    let lang_label = if lang.trim().is_empty() {
        "código".to_string()
    } else {
        lang.trim().to_string()
    };
    let is_diff = lang.trim().eq_ignore_ascii_case("diff");
    let copy_text = code.to_string();

    let body: gpui::AnyElement = if is_diff {
        div()
            .flex()
            .flex_col()
            .w_full()
            .children(code.lines().map(|line| {
                let (bg, fg) = if line.starts_with('+') && !line.starts_with("+++") {
                    (Some(p.diff_add_bg), p.diff_add_fg)
                } else if line.starts_with('-') && !line.starts_with("---") {
                    (Some(p.diff_del_bg), p.diff_del_fg)
                } else {
                    (None, p.label_secondary)
                };
                let mut row = div()
                    .w_full()
                    .px(px(12.))
                    .py(px(1.))
                    .text_color(fg)
                    .child(line.to_string());
                if let Some(bg) = bg {
                    row = row.bg(bg);
                }
                row
            }))
            .into_any_element()
    } else {
        div()
            .px(px(12.))
            .py(px(10.))
            .text_color(p.label_primary)
            .child(code.to_string())
            .into_any_element()
    };

    div()
        .flex()
        .flex_col()
        .w_full()
        .min_w_0()
        .rounded(px(radius::MD))
        .bg(p.markdown_code_block)
        .border_1()
        .border_color(p.border_l2)
        .overflow_hidden()
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .px(px(12.))
                .py(px(6.))
                .border_b_1()
                .border_color(p.border_l1)
                .child(
                    div()
                        .text_size(px(11.))
                        .font_family("monospace")
                        .text_color(p.label_caption)
                        .child(lang_label),
                )
                .child(
                    div()
                        .id(SharedString::from(format!(
                            "md-copy-{}-{}",
                            scope_key, index
                        )))
                        .cursor_pointer()
                        .px(px(8.))
                        .py(px(2.))
                        .rounded(px(6.))
                        .text_size(px(11.))
                        .text_color(p.label_caption)
                        .hover(|style| {
                            style
                                .bg(palette().interactive_bg_hover)
                                .text_color(palette().label_primary)
                        })
                        .active(|style| style.bg(palette().interactive_bg_active))
                        .on_click(cx.listener(move |app, _event, _window, cx| {
                            cx.write_to_clipboard(ClipboardItem::new_string(copy_text.clone()));
                            app.notify_toast("Código copiado.", cx);
                        }))
                        .child("Copiar"),
                ),
        )
        .child(
            div()
                .id(SharedString::from(format!(
                    "md-code-scroll-{}-{}",
                    scope_key, index
                )))
                .w_full()
                .overflow_x_scroll()
                .py(if is_diff { px(6.) } else { px(0.) })
                .font_family("monospace")
                .text_size(px(12.))
                .line_height(px(18.))
                .child(body),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn split_reasoning_extracts_closed_and_streaming_blocks() {
        let plain = split_reasoning("Resposta normal.");
        assert_eq!(plain.reasoning, None);
        assert!(!plain.reasoning_open);
        assert_eq!(plain.body, "Resposta normal.");

        let closed = split_reasoning("<think>Analisando arquivo</think>\nResultado final.");
        assert_eq!(closed.reasoning.as_deref(), Some("Analisando arquivo"));
        assert!(!closed.reasoning_open);
        assert_eq!(closed.body, "Resultado final.");

        let open = split_reasoning("<think>Etapa 1");
        assert_eq!(open.reasoning.as_deref(), Some("Etapa 1"));
        assert!(open.reasoning_open);
        assert_eq!(open.body, "");
    }

    #[test]
    fn parse_blocks_covers_headings_fences_lists_quotes_and_dividers() {
        let md = "\
# Título
Parágrafo um
continua aqui.

```rust
fn main() {}
```

- item A
- item B

1. primeiro
2. segundo

> citação importante

---
";
        let blocks = parse_blocks(md);
        assert_eq!(
            blocks,
            vec![
                MarkdownBlock::Heading {
                    level: 1,
                    text: "Título".to_string()
                },
                MarkdownBlock::Paragraph("Parágrafo um continua aqui.".to_string()),
                MarkdownBlock::CodeBlock {
                    lang: "rust".to_string(),
                    code: "fn main() {}".to_string()
                },
                MarkdownBlock::List {
                    ordered: false,
                    items: vec!["item A".to_string(), "item B".to_string()]
                },
                MarkdownBlock::List {
                    ordered: true,
                    items: vec!["primeiro".to_string(), "segundo".to_string()]
                },
                MarkdownBlock::Blockquote(vec!["citação importante".to_string()]),
                MarkdownBlock::Divider,
            ]
        );
    }

    #[test]
    fn parse_blocks_handles_unclosed_streaming_fence() {
        let blocks = parse_blocks("```diff\n+nova linha\n-velha");
        assert_eq!(
            blocks,
            vec![MarkdownBlock::CodeBlock {
                lang: "diff".to_string(),
                code: "+nova linha\n-velha".to_string()
            }]
        );
    }

    #[test]
    fn parse_inline_keeps_strictly_increasing_valid_utf8_ranges() {
        let p = palette();
        let (plain, highlights) = parse_inline(
            "Veja **ação**, `código`, *ênfase*, ~~antigo~~ e [doc](https://example.com).",
            p,
        );
        assert_eq!(plain, "Veja ação, código, ênfase, antigo e doc.");
        assert_eq!(highlights.len(), 5);
        let mut prev_end = 0;
        for (range, _) in &highlights {
            assert!(range.start >= prev_end);
            assert!(range.start < range.end);
            assert!(plain.is_char_boundary(range.start));
            assert!(plain.is_char_boundary(range.end));
            prev_end = range.end;
        }
    }
}
