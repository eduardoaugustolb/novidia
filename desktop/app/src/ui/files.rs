//! Navegador de arquivos do workspace e prévia de documento/código para a
//! aba `Arquivos` da rightbar (`ui-sidebar-files` + `ui-sidebar-documentpreview`).

use gpui::prelude::*;
use gpui::{
    ClipboardItem, Context, Div, FontWeight, SharedString, StatefulInteractiveElement, Window, div,
    px,
};

use crate::api::models::TurnDiff;
use crate::app::Playground;
use crate::host::{WorkspaceEntry, WorkspaceFile};
use crate::theme::{palette, radius};
use crate::ui::widgets::{Tone, badge, button_small};

/// Badge curta de extensão de arquivo para exibição na árvore.
pub fn file_badge(name: &str, kind: &str) -> String {
    if kind == "dir" {
        return "dir".to_string();
    }
    let ext = name
        .rsplit_once('.')
        .map(|(_, ext)| ext.to_lowercase())
        .unwrap_or_default();
    if ext.is_empty() || ext.len() > 5 {
        "arq".to_string()
    } else {
        ext
    }
}

/// Ordena entradas colocando diretórios antes de arquivos, depois por nome.
pub fn sort_entries(entries: &mut [WorkspaceEntry]) {
    entries.sort_by(|left, right| {
        let left_dir = left.kind == "dir";
        let right_dir = right.kind == "dir";
        right_dir
            .cmp(&left_dir)
            .then_with(|| left.name.to_lowercase().cmp(&right.name.to_lowercase()))
    });
}

/// Filtra entradas por substring no nome ou caminho.
pub fn filter_entries<'a>(entries: &'a [WorkspaceEntry], query: &str) -> Vec<&'a WorkspaceEntry> {
    let needle = query.trim().to_lowercase();
    entries
        .iter()
        .filter(|entry| {
            needle.is_empty()
                || entry.name.to_lowercase().contains(&needle)
                || entry.path.to_lowercase().contains(&needle)
        })
        .collect()
}

/// Renderiza a aba `Arquivos` do dock direito (prévia aberta, revisão de diffs ou árvore do workspace).
pub fn render(app: &Playground, window: &Window, cx: &mut Context<Playground>) -> Div {
    if let Some(preview) = &app.workspace_preview {
        return render_preview(preview, cx);
    }

    let p = palette();
    let session_diffs: Option<&Vec<TurnDiff>> = app
        .active_session
        .as_ref()
        .and_then(|sid| app.turn_diffs.get(sid))
        .filter(|list| !list.is_empty());

    let total_changed_files: usize = session_diffs
        .map(|turns| turns.iter().map(|t| t.files.len()).sum())
        .unwrap_or(0);

    let mut root = div()
        .flex()
        .flex_col()
        .gap(px(10.))
        .size_full()
        .min_h_0();

    if total_changed_files > 0 {
        let showing_diffs = app.show_diffs_in_files;
        root = root.child(
            div()
                .flex()
                .items_center()
                .gap(px(4.))
                .p(px(3.))
                .rounded(px(radius::SM))
                .bg(p.bg_layer_1)
                .border_1()
                .border_color(p.border_l1)
                .child(
                    div()
                        .id("files-mode-tree")
                        .cursor_pointer()
                        .flex_1()
                        .flex()
                        .items_center()
                        .justify_center()
                        .h(px(26.))
                        .rounded(px(6.))
                        .bg(if !showing_diffs {
                            p.bg_layer_2
                        } else {
                            gpui::Rgba { a: 0., ..p.bg_layer_1 }
                        })
                        .text_xs()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(if !showing_diffs {
                            p.label_primary
                        } else {
                            p.label_tertiary
                        })
                        .on_click(cx.listener(|app, _event, _window, cx| {
                            app.show_diffs_in_files = false;
                            cx.notify();
                        }))
                        .child("Arquivos"),
                )
                .child(
                    div()
                        .id("files-mode-diffs")
                        .cursor_pointer()
                        .flex_1()
                        .flex()
                        .items_center()
                        .justify_center()
                        .gap(px(5.))
                        .h(px(26.))
                        .rounded(px(6.))
                        .bg(if showing_diffs {
                            p.bg_layer_2
                        } else {
                            gpui::Rgba { a: 0., ..p.bg_layer_1 }
                        })
                        .text_xs()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(if showing_diffs {
                            p.label_primary
                        } else {
                            p.label_tertiary
                        })
                        .on_click(cx.listener(|app, _event, _window, cx| {
                            app.show_diffs_in_files = true;
                            cx.notify();
                        }))
                        .child(format!("Alterações ({total_changed_files})")),
                ),
        );
    }

    if app.show_diffs_in_files
        && let Some(diffs) = session_diffs
    {
        return root.child(render_diffs(diffs, cx));
    }

    root = root.child(toolbar(app, window, cx));

    if let Some(err) = &app.workspace_preview_error {
        root = root.child(
            div()
                .px(px(10.))
                .py(px(8.))
                .rounded(px(radius::SM))
                .bg(p.state_error_wash)
                .border_1()
                .border_color(p.border_l2)
                .text_xs()
                .text_color(p.state_error)
                .child(err.clone()),
        );
    }

    if let Some(matches) = &app.workspace_search_results {
        root = root.child(search_results_list(matches, cx));
        return root;
    }

    if !app.host_online {
        return root.child(notice_box(
            "Host local offline",
            "Inicie `novidia serve` para navegar pelos arquivos e buscar código no workspace.",
        ));
    }

    if let Some(err) = &app.workspace_files_error {
        return root.child(notice_box("Falha ao listar arquivos", err));
    }

    if !app.workspace_files_loaded {
        return root.child(
            div()
                .py(px(16.))
                .text_xs()
                .text_color(p.label_caption)
                .child("Carregando arquivos do workspace…"),
        );
    }

    let filtered = filter_entries(&app.workspace_files, &app.workspace_search);
    if filtered.is_empty() {
        return root.child(
            div()
                .py(px(16.))
                .text_xs()
                .text_color(p.label_caption)
                .child("Nenhum arquivo encontrado neste diretório."),
        );
    }

    let mut tree = div().flex().flex_col().gap(px(2.));
    for entry in filtered {
        tree = append_entry_rows(tree, app, entry, 0, cx);
    }

    root.child(tree)
}

fn toolbar(app: &Playground, window: &Window, cx: &mut Context<Playground>) -> Div {
    let p = palette();
    let focus = app.workspace_search_focus.clone();
    let is_focused = focus.is_focused(window);

    let search_input = div()
        .id("files-search-input")
        .flex_1()
        .min_w_0()
        .flex()
        .items_center()
        .gap(px(6.))
        .h(px(30.))
        .px(px(10.))
        .rounded(px(radius::SM))
        .bg(p.bg_layer_1)
        .border_1()
        .border_color(if is_focused {
            p.state_business_primary
        } else {
            p.border_l3
        })
        .text_xs()
        .text_color(if app.workspace_search.is_empty() {
            p.label_caption
        } else {
            p.label_primary
        })
        .cursor_text()
        .track_focus(&focus)
        .on_click(cx.listener(|app, _event, window, _cx| {
            app.workspace_search_focus.focus(window);
        }))
        .on_key_down(cx.listener(|app, event: &gpui::KeyDownEvent, window, cx| {
            match event.keystroke.key.as_str() {
                "enter" | "return" => {
                    app.search_workspace(cx);
                    cx.stop_propagation();
                }
                "backspace" => {
                    app.workspace_search.pop();
                    if app.workspace_search.is_empty() {
                        app.workspace_search_results = None;
                    }
                    cx.stop_propagation();
                    cx.notify();
                }
                "escape" => {
                    if !app.workspace_search.is_empty() || app.workspace_search_results.is_some() {
                        app.workspace_search.clear();
                        app.workspace_search_results = None;
                    } else {
                        window.blur();
                    }
                    cx.stop_propagation();
                    cx.notify();
                }
                _ => {
                    if let Some(ch) = crate::ui::composer::key_to_char(event) {
                        app.workspace_search.push(ch);
                        app.workspace_search_results = None;
                        cx.stop_propagation();
                        cx.notify();
                    }
                }
            }
        }))
        .child(div().text_color(p.label_caption).child("⌕"))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .child(if app.workspace_search.is_empty() {
                    "Filtrar ou Enter para buscar…".to_string()
                } else {
                    app.workspace_search.clone()
                }),
        );

    div()
        .flex()
        .items_center()
        .gap(px(6.))
        .child(search_input)
        .child(button_small(
            "Atualizar",
            false,
            cx.listener(|app, _event, _window, cx| {
                app.workspace_search_results = None;
                app.load_workspace_dir(None, cx);
            }),
        ))
}

fn append_entry_rows(
    mut container: Div,
    app: &Playground,
    entry: &WorkspaceEntry,
    depth: usize,
    cx: &mut Context<Playground>,
) -> Div {
    let is_dir = entry.kind == "dir";
    let expanded = is_dir && app.workspace_expanded_dirs.contains(&entry.path);
    container = container.child(entry_row(entry, depth, expanded, cx));

    if expanded && let Some(children) = app.workspace_dir_children.get(&entry.path) {
        for child in children {
            container = append_entry_rows(container, app, child, depth + 1, cx);
        }
    }
    container
}

fn entry_row(
    entry: &WorkspaceEntry,
    depth: usize,
    expanded: bool,
    cx: &mut Context<Playground>,
) -> gpui::Stateful<Div> {
    let p = palette();
    let is_dir = entry.kind == "dir";
    let path_for_open = entry.path.clone();
    let path_for_mention = entry.path.clone();
    let group_name: SharedString = format!("file-row-{}", entry.path).into();

    div()
        .id(SharedString::from(format!("files-entry-{}", entry.path)))
        .group(group_name.clone())
        .cursor_pointer()
        .flex()
        .items_center()
        .gap(px(6.))
        .h(px(28.))
        .pl(px(8.0 + depth as f32 * 14.0))
        .pr(px(6.))
        .rounded(px(radius::SM))
        .hover(|style| style.bg(palette().interactive_bg_hover))
        .active(|style| style.bg(palette().interactive_bg_active))
        .on_click(cx.listener(move |app, _event, _window, cx| {
            if is_dir {
                app.toggle_workspace_dir(path_for_open.clone(), cx);
            } else {
                app.open_workspace_file(path_for_open.clone(), cx);
            }
        }))
        .child(
            div()
                .w(px(12.))
                .flex_none()
                .text_xs()
                .text_color(p.label_caption)
                .child(if is_dir {
                    if expanded { "▾" } else { "▸" }
                } else {
                    " "
                }),
        )
        .child(
            div()
                .px(px(5.))
                .py(px(1.))
                .rounded(px(4.))
                .bg(p.specific_selector)
                .font_family("monospace")
                .text_size(px(10.))
                .text_color(if is_dir {
                    p.state_business_primary
                } else {
                    p.label_caption
                })
                .child(file_badge(&entry.name, &entry.kind)),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_xs()
                .font_weight(if is_dir {
                    FontWeight::MEDIUM
                } else {
                    FontWeight::NORMAL
                })
                .text_color(p.label_primary)
                .child(entry.name.clone()),
        )
        .when(!is_dir, |this| {
            this.child(
                div()
                    .text_size(px(10.))
                    .text_color(p.label_caption)
                    .child(crate::ui::widgets::bytes(entry.size as i64)),
            )
        })
        .child(
            div()
                .id(SharedString::from(format!("files-mention-{}", entry.path)))
                .cursor_pointer()
                .px(px(5.))
                .py(px(1.))
                .rounded(px(4.))
                .text_size(px(11.))
                .text_color(p.state_business_primary)
                .opacity(0.)
                .group_hover(group_name, |style| style.opacity(1.))
                .hover(|style| style.bg(palette().interactive_bg_active))
                .on_click(cx.listener(move |app, _event, window, cx| {
                    cx.stop_propagation();
                    app.insert_mention_into_composer(&path_for_mention, window, cx);
                }))
                .child("@"),
        )
}

fn search_results_list(
    matches: &[crate::host::WorkspaceMatch],
    cx: &mut Context<Playground>,
) -> Div {
    let p = palette();
    if matches.is_empty() {
        return notice_box(
            "Nenhuma ocorrência",
            "O texto pesquisado não foi encontrado nos arquivos do workspace.",
        );
    }

    let mut list = div().flex().flex_col().gap(px(6.));
    list = list.child(
        div()
            .flex()
            .items_center()
            .justify_between()
            .child(
                div()
                    .text_xs()
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(p.label_secondary)
                    .child(format!("{} ocorrências", matches.len())),
            )
            .child(button_small(
                "Limpar busca",
                false,
                cx.listener(|app, _event, _window, cx| {
                    app.workspace_search.clear();
                    app.workspace_search_results = None;
                    cx.notify();
                }),
            )),
    );

    for (idx, item) in matches.iter().enumerate() {
        let path = item.path.clone();
        list = list.child(
            div()
                .id(SharedString::from(format!("files-match-{}", idx)))
                .cursor_pointer()
                .flex()
                .flex_col()
                .gap(px(2.))
                .p(px(8.))
                .rounded(px(radius::SM))
                .bg(p.card_fill)
                .border_1()
                .border_color(p.border_l1)
                .hover(|style| style.bg(palette().interactive_bg_hover))
                .on_click(cx.listener(move |app, _event, _window, cx| {
                    app.open_workspace_file(path.clone(), cx);
                }))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(6.))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .font_family("monospace")
                                .text_xs()
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(p.state_business_primary)
                                .child(item.path.clone()),
                        )
                        .child(
                            div()
                                .text_size(px(10.))
                                .text_color(p.label_caption)
                                .child(format!("L{}:{}", item.line, item.column)),
                        ),
                )
                .child(
                    div()
                        .truncate()
                        .font_family("monospace")
                        .text_size(px(11.))
                        .text_color(p.label_secondary)
                        .child(item.text.trim().to_string()),
                ),
        );
    }
    list
}

fn render_preview(file: &WorkspaceFile, cx: &mut Context<Playground>) -> Div {
    let p = palette();
    let mention_path = file.path.clone();
    let copy_content = file.content.clone();

    let header = div()
        .flex()
        .items_center()
        .justify_between()
        .gap(px(6.))
        .pb(px(8.))
        .border_b_1()
        .border_color(p.border_l2)
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(6.))
                .min_w_0()
                .flex_1()
                .child(button_small(
                    "← Arquivos",
                    false,
                    cx.listener(|app, _event, _window, cx| {
                        app.close_workspace_file(cx);
                    }),
                ))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .font_family("monospace")
                        .text_xs()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(p.label_primary)
                        .child(file.path.clone()),
                ),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(4.))
                .flex_none()
                .child(badge(
                    crate::ui::widgets::bytes(file.size as i64),
                    if file.truncated {
                        Tone::Waiting
                    } else {
                        Tone::Muted
                    },
                ))
                .child(button_small(
                    "@ Mencionar",
                    false,
                    cx.listener(move |app, _event, window, cx| {
                        app.insert_mention_into_composer(&mention_path, window, cx);
                    }),
                ))
                .child(button_small(
                    "Copiar",
                    false,
                    cx.listener(move |app, _event, _window, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(copy_content.clone()));
                        app.notify_toast("Arquivo copiado.", cx);
                    }),
                )),
        );

    let lines = div()
        .id("files-preview-scroll")
        .flex_1()
        .min_h_0()
        .overflow_y_scroll()
        .p(px(10.))
        .rounded(px(radius::MD))
        .bg(p.markdown_code_block)
        .border_1()
        .border_color(p.border_l1)
        .font_family("monospace")
        .text_size(px(12.))
        .line_height(px(18.))
        .child(
            div()
                .flex()
                .flex_col()
                .children(
                    file.content
                        .lines()
                        .take(1000)
                        .enumerate()
                        .map(|(idx, line)| {
                            div()
                                .flex()
                                .gap(px(10.))
                                .child(
                                    div()
                                        .w(px(34.))
                                        .flex_none()
                                        .text_color(p.label_caption)
                                        .child(format!("{:>3}", idx + 1)),
                                )
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .text_color(p.label_primary)
                                        .child(line.to_string()),
                                )
                        }),
                ),
        );

    div()
        .flex()
        .flex_col()
        .gap(px(8.))
        .size_full()
        .min_h_0()
        .child(header)
        .child(lines)
}

fn render_diffs(turns: &[TurnDiff], cx: &mut Context<Playground>) -> Div {
    let p = palette();
    let total_added: usize = turns.iter().map(|t| t.total_added).sum();
    let total_removed: usize = turns.iter().map(|t| t.total_removed).sum();
    let total_files: usize = turns.iter().map(|t| t.files.len()).sum();

    let mut container = div()
        .flex()
        .flex_col()
        .gap(px(10.))
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .px(px(10.))
                .py(px(8.))
                .rounded(px(radius::SM))
                .bg(p.card_fill)
                .border_1()
                .border_color(p.border_l2)
                .child(
                    div()
                        .text_xs()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(p.label_primary)
                        .child(format!("{total_files} arquivo(s) alterado(s)")),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .font_family("monospace")
                        .text_xs()
                        .child(div().text_color(p.diff_add_fg).child(format!("+{total_added}")))
                        .child(div().text_color(p.diff_del_fg).child(format!("-{total_removed}"))),
                ),
        );

    for (t_idx, turn) in turns.iter().enumerate() {
        for (f_idx, file) in turn.files.iter().enumerate() {
            let open_path = file.path.clone();
            let op_label = match file.operation.as_str() {
                "create" | "write" => "Novo",
                "delete" | "remove" => "Removido",
                _ => "Editado",
            };
            let patch_lines: Vec<Div> = file
                .patch
                .lines()
                .take(240)
                .map(|line| {
                    let (bg, fg) = if line.starts_with('+') && !line.starts_with("+++") {
                        (Some(p.diff_add_bg), p.diff_add_fg)
                    } else if line.starts_with('-') && !line.starts_with("---") {
                        (Some(p.diff_del_bg), p.diff_del_fg)
                    } else if line.starts_with("@@") {
                        (None, p.state_business_primary)
                    } else {
                        (None, p.label_secondary)
                    };
                    let mut row = div()
                        .w_full()
                        .px(px(8.))
                        .py(px(1.))
                        .font_family("monospace")
                        .text_size(px(11.5))
                        .line_height(px(16.))
                        .text_color(fg)
                        .child(if line.is_empty() {
                            " ".to_string()
                        } else {
                            line.to_string()
                        });
                    if let Some(bg) = bg {
                        row = row.bg(bg);
                    }
                    row
                })
                .collect();

            container = container.child(
                div()
                    .flex()
                    .flex_col()
                    .rounded(px(radius::MD))
                    .bg(p.card_fill)
                    .border_1()
                    .border_color(p.border_l2)
                    .overflow_hidden()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px(8.))
                            .px(px(10.))
                            .py(px(8.))
                            .bg(p.bg_layer_2)
                            .border_b_1()
                            .border_color(p.border_l1)
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(6.))
                                    .min_w_0()
                                    .flex_1()
                                    .child(badge(op_label, Tone::Api))
                                    .child(
                                        div()
                                            .truncate()
                                            .font_family("monospace")
                                            .text_xs()
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(p.label_primary)
                                            .child(file.path.clone()),
                                    ),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(8.))
                                    .flex_none()
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(px(4.))
                                            .font_family("monospace")
                                            .text_xs()
                                            .child(
                                                div()
                                                    .text_color(p.diff_add_fg)
                                                    .child(format!("+{}", file.added)),
                                            )
                                            .child(
                                                div()
                                                    .text_color(p.diff_del_fg)
                                                    .child(format!("-{}", file.removed)),
                                            ),
                                    )
                                    .child(button_small(
                                        "Abrir",
                                        false,
                                        cx.listener(move |app, _event, _window, cx| {
                                            app.open_workspace_file(open_path.clone(), cx);
                                        }),
                                    )),
                            ),
                    )
                    .when(!patch_lines.is_empty(), |this| {
                        this.child(
                            div()
                                .id(SharedString::from(format!("diff-scroll-{t_idx}-{f_idx}")))
                                .max_h(px(280.))
                                .overflow_y_scroll()
                                .overflow_x_scroll()
                                .py(px(6.))
                                .bg(p.markdown_code_block)
                                .children(patch_lines),
                        )
                    }),
            );
        }
    }

    container
}

fn notice_box(title: &str, body: &str) -> Div {
    let p = palette();
    div()
        .flex()
        .flex_col()
        .gap(px(4.))
        .p(px(14.))
        .rounded(px(radius::LG))
        .bg(p.card_fill)
        .border_1()
        .border_color(p.border_l2)
        .child(
            div()
                .text_sm()
                .font_weight(FontWeight::MEDIUM)
                .text_color(p.label_secondary)
                .child(title.to_string()),
        )
        .child(
            div()
                .text_xs()
                .text_color(p.label_caption)
                .child(body.to_string()),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(name: &str, kind: &str) -> WorkspaceEntry {
        WorkspaceEntry {
            name: name.to_string(),
            path: name.to_string(),
            kind: kind.to_string(),
            size: 120,
            modified_ms: 0,
        }
    }

    #[test]
    fn file_badge_extracts_short_extensions_and_dirs() {
        assert_eq!(file_badge("src", "dir"), "dir");
        assert_eq!(file_badge("main.rs", "file"), "rs");
        assert_eq!(file_badge("Makefile", "file"), "arq");
    }

    #[test]
    fn sort_entries_places_directories_before_files() {
        let mut items = vec![
            entry("Cargo.toml", "file"),
            entry("src", "dir"),
            entry("app.rs", "file"),
            entry("crates", "dir"),
        ];
        sort_entries(&mut items);
        let names: Vec<&str> = items.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names, vec!["crates", "src", "app.rs", "Cargo.toml"]);
    }

    #[test]
    fn filter_entries_matches_case_insensitively() {
        let items = vec![entry("README.md", "file"), entry("src", "dir")];
        assert_eq!(filter_entries(&items, "readme").len(), 1);
        assert_eq!(filter_entries(&items, "").len(), 2);
    }
}
