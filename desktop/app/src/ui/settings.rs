use std::cell::RefCell;

use gpui::prelude::*;
use gpui::{AnimationExt, Div, SharedString, Stateful, StatefulInteractiveElement, div, px};

use crate::app::Playground;
use crate::theme::{ThemeMode, mode, palette, radius, set_mode, solid};
use crate::ui::layout::{PAGE_PAD_X, PAGE_PAD_Y, SECTION_GAP};

/// Paleta ativa (respeita a troca de tema em runtime).
fn pal() -> &'static crate::theme::Palette {
    palette()
}

/// Seções do painel de Preferences, na ordem do dsh.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum SettingsSection {
    General,
    Models,
    Proxy,
    Shortcuts,
}

impl SettingsSection {
    pub const ALL: [SettingsSection; 4] = [
        SettingsSection::General,
        SettingsSection::Models,
        SettingsSection::Proxy,
        SettingsSection::Shortcuts,
    ];

    /// Rótulo da navegação (pt-BR).
    pub fn label(self) -> &'static str {
        match self {
            SettingsSection::General => "Geral",
            SettingsSection::Models => "Modelos",
            SettingsSection::Proxy => "Backend",
            SettingsSection::Shortcuts => "Atalhos",
        }
    }

    /// Ícone textual de 16px exibido antes do rótulo.
    pub fn icon(self) -> &'static str {
        match self {
            SettingsSection::General => "⚙",
            SettingsSection::Models => "◈",
            SettingsSection::Proxy => "⇄",
            SettingsSection::Shortcuts => "⌘",
        }
    }
}

thread_local! {
    /// Seção ativa de settings.
    static ACTIVE_SECTION: RefCell<SettingsSection> =
        const { RefCell::new(SettingsSection::General) };
}

/// Lê a seção ativa (fallback: General).
fn active_section() -> SettingsSection {
    ACTIVE_SECTION.with(|cell| *cell.borrow())
}

/// Define a seção ativa.
fn set_active_section(section: SettingsSection) {
    ACTIVE_SECTION.with(|cell| *cell.borrow_mut() = section);
}

/// Painel de Preferences no padrão do dsh: nav responsiva (212px lateral em
/// janelas amplas, ou barra horizontal no topo em telas estreitas) e conteúdo
/// com cards de raio 20px e rows de preferência divididas por hairline.
pub fn settings(app: &Playground, cx: &mut Context<Playground>) -> impl IntoElement {
    let section = active_section();
    let cols = crate::ui::shell::columns(app);
    let compact = cols.center < 740.0;

    let section_body = match section {
        SettingsSection::General => general_section(app, cx),
        SettingsSection::Models => models_section(app, cx),
        SettingsSection::Proxy => proxy_section(app, cx),
        SettingsSection::Shortcuts => shortcuts_section(cx),
    }
    .with_animation(
        ("settings-section-enter", section as usize),
        gpui::Animation::new(crate::ui::motion::DURATION_FAST)
            .with_easing(crate::ui::motion::ease_out_emil),
        |el, delta| el.opacity(delta),
    );

    let content = div()
        .id("settings-content")
        .flex_1()
        .min_w_0()
        .min_h_0()
        .overflow_y_scroll()
        .px(px(if compact { 16. } else { PAGE_PAD_X }))
        .py(px(if compact { 16. } else { PAGE_PAD_Y }))
        .child(div().w_full().max_w(px(820.)).mx_auto().child(section_body));

    let body = if compact {
        let mut strip = div()
            .flex()
            .items_center()
            .gap(px(4.))
            .px(px(12.))
            .py(px(8.))
            .border_b_1()
            .border_color(pal().border_l2)
            .bg(pal().bg_layer_1);
        for item in SettingsSection::ALL {
            strip = strip.child(compact_nav_item(item, item == section, cx));
        }
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .child(strip)
            .child(content)
    } else {
        let mut nav = div()
            .flex()
            .flex_col()
            .gap(px(2.))
            .w(px(212.))
            .flex_shrink_0()
            .p(px(8.))
            .border_r_1()
            .border_color(pal().border_l1)
            .bg(pal().bg_layer_1);
        for item in SettingsSection::ALL {
            nav = nav.child(nav_item(item, item == section, cx));
        }
        div().flex().flex_1().min_h_0().child(nav).child(content)
    };

    div()
        .flex()
        .flex_col()
        .size_full()
        .min_w_0()
        .child(crate::ui::shell::header(
            app,
            cx,
            "Configurações",
            "Preferências visuais, modelos, conexão e atalhos.",
            div(),
        ))
        .child(body)
}

/// Célula da nav lateral: 40px, raio 12, ícone textual 16px + rótulo 14px.
fn nav_item(section: SettingsSection, active: bool, cx: &mut Context<Playground>) -> Stateful<Div> {
    let mut item = div()
        .id(SharedString::from(format!("settings-nav-{:?}", section)))
        .flex()
        .items_center()
        .gap(px(10.))
        .h(px(40.))
        .px(px(12.))
        .rounded(px(radius::MD))
        .text_sm()
        .font_weight(if active {
            gpui::FontWeight::MEDIUM
        } else {
            gpui::FontWeight::NORMAL
        })
        .cursor_pointer()
        .hover(move |style| {
            style.bg(if active {
                pal().interactive_bg_active
            } else {
                pal().interactive_bg_hover
            })
        })
        .active(|style| style.bg(pal().interactive_bg_active));
    item = if active {
        item.bg(pal().sidebar_nav_item_active)
            .text_color(pal().label_primary)
    } else {
        item.text_color(pal().label_secondary)
    };
    item.on_click(cx.listener(move |_app, _event, _window, cx| {
        set_active_section(section);
        cx.notify();
    }))
    .child(
        div()
            .w(px(16.))
            .flex()
            .justify_center()
            .text_color(if active {
                pal().state_business_primary
            } else {
                pal().label_tertiary
            })
            .child(section.icon()),
    )
    .child(section.label())
}

/// Célula compacta para o modo estreito (barra superior).
fn compact_nav_item(
    section: SettingsSection,
    active: bool,
    cx: &mut Context<Playground>,
) -> Stateful<Div> {
    div()
        .id(SharedString::from(format!(
            "settings-compact-nav-{:?}",
            section
        )))
        .flex()
        .items_center()
        .gap(px(6.))
        .h(px(32.))
        .px(px(12.))
        .rounded(px(radius::SM))
        .bg(if active {
            pal().sidebar_nav_item_active
        } else {
            gpui::Rgba {
                a: 0.,
                ..pal().bg_layer_1
            }
        })
        .text_xs()
        .font_weight(gpui::FontWeight::MEDIUM)
        .text_color(if active {
            pal().label_primary
        } else {
            pal().label_secondary
        })
        .cursor_pointer()
        .hover(|style| style.bg(pal().interactive_bg_hover))
        .active(|style| style.bg(pal().interactive_bg_active))
        .on_click(cx.listener(move |_app, _event, _window, cx| {
            set_active_section(section);
            cx.notify();
        }))
        .child(section.icon())
        .child(section.label())
}

/// Título de seção: 18px/28, peso 500.
fn section_title(label: &str) -> Div {
    div()
        .text_size(px(18.))
        .line_height(px(28.))
        .font_weight(gpui::FontWeight::MEDIUM)
        .text_color(pal().label_primary)
        .child(label.to_string())
}

/// Card de preferências: raio 20px, fundo card-fill, borda hairline.
fn preference_card(rows: Vec<Div>) -> Div {
    let mut card = div()
        .flex()
        .flex_col()
        .rounded(px(radius::XL))
        .bg(pal().card_fill)
        .border_1()
        .border_color(pal().border_l1)
        .px(px(16.))
        .py(px(4.));
    for (index, row) in rows.into_iter().enumerate() {
        if index > 0 {
            card = card.child(div().h(px(1.)).w_full().bg(pal().border_l1));
        }
        card = card.child(row);
    }
    card
}

/// Row de preferência padrão: padding `14px 0`, título 14/22, descrição
/// 12/18 em caption e controle à direita.
fn preference_row(title: &str, description: &str, control: Option<gpui::AnyElement>) -> Div {
    let mut row = div()
        .flex()
        .items_center()
        .justify_between()
        .gap(px(16.))
        .py(px(14.));
    let mut text = div()
        .flex()
        .flex_col()
        .gap(px(2.))
        .flex_1()
        .min_w_0()
        .child(
            div()
                .text_sm()
                .line_height(px(22.))
                .text_color(pal().label_primary)
                .child(title.to_string()),
        );
    if !description.is_empty() {
        text = text.child(
            div()
                .text_xs()
                .line_height(px(18.))
                .text_color(pal().label_caption)
                .child(description.to_string()),
        );
    }
    row = row.child(text);
    if let Some(control) = control {
        row = row.child(div().flex_none().child(control));
    }
    row
}

/// Switch clicável 36×20 (thumb 16); `on` pinta com `brand-primary`.
fn interactive_switch(
    id: &'static str,
    on: bool,
    on_click: impl Fn(&gpui::ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static,
) -> Stateful<Div> {
    let thumb = div().size(px(16.)).rounded_full().bg(if on {
        pal().label_on_color
    } else {
        pal().label_tertiary
    });
    div()
        .id(id)
        .cursor_pointer()
        .flex()
        .items_center()
        .w(px(36.))
        .h(px(20.))
        .rounded_full()
        .bg(if on {
            pal().brand_primary
        } else {
            pal().border_l3
        })
        .px(px(2.))
        .active(|style| style.opacity(0.82))
        .on_click(on_click)
        .child(if on {
            div().flex().flex_1().justify_end().child(thumb)
        } else {
            div().child(thumb)
        })
}

/// Select-pill de 34px de altura com o rótulo atual.
fn select_pill(label: &str) -> Div {
    div()
        .flex()
        .items_center()
        .h(px(34.))
        .px(px(12.))
        .rounded(px(radius::MD))
        .bg(pal().specific_selector)
        .border_1()
        .border_color(pal().border_l2)
        .text_sm()
        .text_color(pal().label_secondary)
        .child(label.to_string())
}

/// Botão pequeno (30px, raio 8) para ações do painel.
fn small_button(
    label: &str,
    on_click: impl Fn(&gpui::ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static,
) -> Stateful<Div> {
    div()
        .id(SharedString::from(format!("settings-btn-{}", label)))
        .flex()
        .items_center()
        .h(px(30.))
        .px(px(12.))
        .rounded(px(radius::SM))
        .bg(pal().specific_selector)
        .border_1()
        .border_color(pal().border_l2)
        .text_xs()
        .font_weight(gpui::FontWeight::MEDIUM)
        .text_color(pal().label_primary)
        .cursor_pointer()
        .hover(|style| style.bg(pal().interactive_bg_hover))
        .active(|style| style.bg(pal().interactive_bg_active))
        .on_click(on_click)
        .child(label.to_string())
}

/// Dot de estado com rótulo (a cor nunca substitui o texto).
fn status_row(label: &str, ok: bool) -> Div {
    div()
        .flex()
        .items_center()
        .gap(px(8.))
        .child(div().size(px(8.)).rounded_full().bg(if ok {
            pal().state_success
        } else {
            pal().state_error
        }))
        .child(
            div()
                .text_sm()
                .text_color(pal().label_secondary)
                .child(label.to_string()),
        )
}

/// Mini swatch visual de tema (fundo + ponto de destaque centralizado).
/// 14px com borda de 1px = 12px internos; ponto de 6px garante 3px exatos de cada lado.
fn theme_swatch(bg_hex: u32, accent_hex: u32) -> Div {
    div()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(14.))
        .rounded_full()
        .bg(solid(bg_hex))
        .border_1()
        .border_color(pal().border_l3)
        .child(div().size(px(6.)).rounded_full().bg(solid(accent_hex)))
}

/// Seção General: todos os controles interativos e persistidos em `layout.json`.
fn general_section(app: &Playground, cx: &mut Context<Playground>) -> Div {
    let dark_active = mode() == ThemeMode::Dark;
    let theme_control = div()
        .flex()
        .items_center()
        .gap(px(4.))
        .p(px(2.))
        .rounded(px(radius::MD))
        .bg(pal().specific_selector)
        .child(
            div()
                .id("settings-theme-dark")
                .flex()
                .items_center()
                .gap(px(6.))
                .px(px(10.))
                .h(px(28.))
                .rounded(px(radius::SM))
                .when(dark_active, |item| item.bg(pal().sidebar_nav_item_active))
                .text_xs()
                .font_weight(gpui::FontWeight::MEDIUM)
                .text_color(if dark_active {
                    pal().label_primary
                } else {
                    pal().label_caption
                })
                .cursor_pointer()
                .hover(|style| style.bg(pal().interactive_bg_hover))
                .active(|style| style.bg(pal().interactive_bg_active))
                .on_click(cx.listener(|_app, _event, _window, cx| {
                    set_mode(ThemeMode::Dark);
                    cx.notify();
                }))
                .child(theme_swatch(0x11100F, 0xF2E4CB))
                .child("Escuro"),
        )
        .child(
            div()
                .id("settings-theme-light")
                .flex()
                .items_center()
                .gap(px(6.))
                .px(px(10.))
                .h(px(28.))
                .rounded(px(radius::SM))
                .when(!dark_active, |item| item.bg(pal().sidebar_nav_item_active))
                .text_xs()
                .font_weight(gpui::FontWeight::MEDIUM)
                .text_color(if dark_active {
                    pal().label_caption
                } else {
                    pal().label_primary
                })
                .cursor_pointer()
                .hover(|style| style.bg(pal().interactive_bg_hover))
                .active(|style| style.bg(pal().interactive_bg_active))
                .on_click(cx.listener(|_app, _event, _window, cx| {
                    set_mode(ThemeMode::Light);
                    cx.notify();
                }))
                .child(theme_swatch(0xFAF7F2, 0x7A6348))
                .child("Claro"),
        );

    let density = app.layout.density;
    let density_control = div()
        .flex()
        .items_center()
        .gap(px(2.))
        .p(px(2.))
        .rounded(px(radius::MD))
        .bg(pal().specific_selector)
        .children(
            [(1_u8, "Compacta"), (0_u8, "Padrão"), (2_u8, "Confortável")].map(|(value, label)| {
                let active = density == value;
                div()
                    .id(SharedString::from(format!("settings-density-{}", value)))
                    .px(px(10.))
                    .h(px(28.))
                    .flex()
                    .items_center()
                    .rounded(px(radius::SM))
                    .when(active, |item| item.bg(pal().sidebar_nav_item_active))
                    .text_xs()
                    .font_weight(gpui::FontWeight::MEDIUM)
                    .text_color(if active {
                        pal().label_primary
                    } else {
                        pal().label_caption
                    })
                    .cursor_pointer()
                    .hover(|style| style.bg(pal().interactive_bg_hover))
                    .on_click(cx.listener(move |app, _event, _window, cx| {
                        app.layout.set_density(value);
                        cx.notify();
                    }))
                    .child(label)
            }),
        );

    let enter_desc = if app.layout.enter_to_send {
        "Enter envia a mensagem; Shift+Enter insere uma quebra de linha."
    } else {
        "Ctrl+Enter envia a mensagem; Enter insere uma quebra de linha."
    };

    div()
        .flex()
        .flex_col()
        .gap(px(16.))
        .child(section_title("Geral"))
        .child(preference_card(vec![
            preference_row(
                "Tema",
                "Alternância imediata entre os temas escuro e claro da interface.",
                Some(theme_control.into_any_element()),
            ),
            preference_row(
                "Densidade das sessões",
                "Ajusta a altura e o nível de detalhes das linhas na barra lateral.",
                Some(density_control.into_any_element()),
            ),
            preference_row(
                "Enviar com Enter",
                enter_desc,
                Some(
                    interactive_switch(
                        "settings-switch-enter",
                        app.layout.enter_to_send,
                        cx.listener(|app, _event, _window, cx| {
                            app.layout.toggle_enter_to_send();
                            cx.notify();
                        }),
                    )
                    .into_any_element(),
                ),
            ),
            preference_row(
                "Modo Verbose da timeline",
                "Mantém blocos de raciocínio e chamadas de ferramentas expandidos por padrão.",
                Some(
                    interactive_switch(
                        "settings-switch-verbose",
                        app.layout.verbose_timeline,
                        cx.listener(|app, _event, _window, cx| {
                            app.layout.toggle_verbose_timeline();
                            cx.notify();
                        }),
                    )
                    .into_any_element(),
                ),
            ),
            preference_row(
                "Modo Plano no compositor",
                "Destaca a intenção de planejamento antes da execução de alterações.",
                Some(
                    interactive_switch(
                        "settings-switch-plan",
                        app.layout.plan_mode,
                        cx.listener(|app, _event, _window, cx| {
                            app.layout.toggle_plan_mode();
                            cx.notify();
                        }),
                    )
                    .into_any_element(),
                ),
            ),
            update_preference_row(app, cx),
            preference_row(
                "Assistente inicial",
                "Reabre a configuração guiada de tema, projeto e modelo padrão.",
                Some(
                    small_button(
                        "Reabrir onboarding",
                        cx.listener(|app, _event, _window, cx| {
                            app.open_onboarding(cx);
                        }),
                    )
                    .into_any_element(),
                ),
            ),
        ]))
}

/// Seção Models: catálogo do proxy com modo Automático e destaque do modelo ativo.
fn update_preference_row(app: &Playground, cx: &mut Context<Playground>) -> Div {
    let current = crate::updater::current_version();
    let title = format!("Versão do app (v{current})");
    let update = app.desktop_update.as_ref();
    let available = update.is_some_and(|u| u.update_available);

    let desc = if let Some(msg) = &app.desktop_update_message {
        msg.clone()
    } else if let Some(u) = update.filter(|u| u.update_available) {
        format!("Atualização v{} disponível no GitHub.", u.latest)
    } else {
        "Verifique ou aplique atualizações do AppImage.".to_string()
    };

    let action = if available {
        let latest = update.map(|u| u.latest.as_str()).unwrap_or("");
        let label = if app.desktop_update_applying {
            "Atualizando...".to_string()
        } else {
            format!("Atualização v{latest} disponível")
        };
        div()
            .id("settings-apply-update")
            .px(px(10.))
            .h(px(28.))
            .flex()
            .items_center()
            .rounded(px(radius::SM))
            .bg(pal().sidebar_nav_item_active)
            .text_xs()
            .font_weight(gpui::FontWeight::MEDIUM)
            .text_color(pal().label_primary)
            .cursor_pointer()
            .hover(|s| s.opacity(0.85))
            .on_click(cx.listener(|app, _event, _window, cx| {
                app.apply_desktop_update(cx);
            }))
            .child(label)
            .into_any_element()
    } else {
        div()
            .id("settings-check-update")
            .px(px(10.))
            .h(px(28.))
            .flex()
            .items_center()
            .rounded(px(radius::SM))
            .bg(pal().specific_selector)
            .text_xs()
            .font_weight(gpui::FontWeight::MEDIUM)
            .text_color(pal().label_secondary)
            .cursor_pointer()
            .hover(|s| s.bg(pal().interactive_bg_hover))
            .on_click(cx.listener(|app, _event, _window, cx| {
                app.check_for_updates(cx);
            }))
            .child("Verificar")
            .into_any_element()
    };

    preference_row(&title, &desc, Some(action))
}

fn models_section(app: &Playground, cx: &mut Context<Playground>) -> Div {
    let mut rows = Vec::new();
    let auto_active = app.selected_model.is_none();
    rows.push(model_choice_row(
        "settings-model-auto",
        "Automático",
        "O orquestrador escolhe o modelo mais saudável e rápido.",
        auto_active,
        None,
        cx,
    ));

    if app.models.is_empty() {
        rows.push(preference_row(
            "Nenhum modelo adicional carregado",
            "Os modelos aparecem quando o proxy responde à consulta.",
            None,
        ));
    } else {
        for model in &app.models {
            let id = model.id.clone();
            let active = app.selected_model.as_deref() == Some(id.as_str());
            let desc = match model.context_length {
                Some(context) => {
                    format!(
                        "Janela de contexto: {} tokens",
                        crate::ui::widgets::number(context)
                    )
                }
                None => "Janela de contexto não informada.".to_string(),
            };
            rows.push(model_choice_row(
                SharedString::from(format!("settings-model-{}", id)),
                &model.id,
                &desc,
                active,
                Some(id),
                cx,
            ));
        }
    }

    div()
        .flex()
        .flex_col()
        .gap(px(16.))
        .child(section_title("Modelos"))
        .child(preference_card(rows))
}

fn model_choice_row(
    element_id: impl Into<SharedString>,
    title: &str,
    description: &str,
    active: bool,
    value: Option<String>,
    cx: &mut Context<Playground>,
) -> Div {
    let control = if active {
        Some(
            div()
                .flex()
                .items_center()
                .gap(px(6.))
                .px(px(10.))
                .py(px(4.))
                .rounded_full()
                .bg(pal().sidebar_nav_item_active)
                .text_xs()
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .text_color(pal().state_business_primary)
                .child("✓ Ativo")
                .into_any_element(),
        )
    } else {
        None
    };

    div().child(
        div()
            .id(element_id.into())
            .cursor_pointer()
            .px(px(10.))
            .rounded(px(radius::MD))
            .when(active, |item| item.bg(pal().interactive_bg_hover))
            .hover(|style| style.bg(pal().interactive_bg_hover))
            .active(|style| style.bg(pal().interactive_bg_active))
            .on_click(cx.listener(move |app, _event, _window, cx| {
                app.select_model(value.clone(), cx);
                app.notify_toast("Modelo padrão atualizado.", cx);
            }))
            .child(preference_row(title, description, control)),
    )
}

/// Seção Proxy: endpoint em uso, status de conexão e ações públicas do app.
fn proxy_section(app: &Playground, cx: &mut Context<Playground>) -> Div {
    let openai_endpoint = format!("{}/v1", app.origin.trim_end_matches('/'));
    let sync = small_button(
        "Sincronizar chaves",
        cx.listener(|app, _event, _window, cx| app.sync_keys(cx)),
    );
    let restart = small_button(
        "Reiniciar proxy",
        cx.listener(|app, _event, _window, cx| app.restart_proxy(cx)),
    );
    let actions = div()
        .flex()
        .items_center()
        .gap(px(8.))
        .child(sync)
        .child(restart);

    div()
        .flex()
        .flex_col()
        .gap(px(SECTION_GAP))
        .child(section_title("Backend"))
        .child(preference_card(vec![
            preference_row(
                "Endpoint",
                "Origem do proxy NVIDIA em uso por este app.",
                Some(select_pill(&app.origin).into_any_element()),
            ),
            preference_row(
                "API OpenAI (/v1)",
                "Base usada para listar modelos (/v1/models) e chat (/v1/chat/completions).",
                Some(select_pill(&openai_endpoint).into_any_element()),
            ),
            preference_row(
                "Conexão",
                if app.online {
                    "O proxy responde às consultas de estado e modelos."
                } else {
                    "O proxy não respondeu. Inicie com `bun run playground serve`."
                },
                Some(
                    status_row(if app.online { "Online" } else { "Offline" }, app.online)
                        .into_any_element(),
                ),
            ),
            preference_row(
                "Sessão do harness",
                if app.host_online {
                    "O host local está publicado e acessível."
                } else {
                    "O host local não foi encontrado."
                },
                Some(
                    status_row(
                        if app.host_online { "Online" } else { "Offline" },
                        app.host_online,
                    )
                    .into_any_element(),
                ),
            ),
            preference_row(
                "Ações",
                "Sincronização de chaves e reinício do proxy.",
                Some(actions.into_any_element()),
            ),
        ]))
}

/// Seção Shortcuts: catálogo completo + atalho para o diálogo flutuante.
fn shortcuts_section(cx: &mut Context<Playground>) -> Div {
    div()
        .flex()
        .flex_col()
        .gap(px(16.))
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap(px(12.))
                .child(section_title("Atalhos"))
                .child(small_button(
                    "Abrir referência rápida (Ctrl+/)",
                    cx.listener(|app, _event, window, cx| {
                        app.toggle_shortcuts_dialog(window, cx);
                    }),
                )),
        )
        .child(preference_card(crate::ui::shortcuts::shortcuts_card_rows()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sections_have_unique_labels() {
        let mut labels: Vec<&str> = SettingsSection::ALL
            .iter()
            .map(|section| section.label())
            .collect();
        labels.sort_unstable();
        let count = labels.len();
        labels.dedup();
        assert_eq!(labels.len(), count);
    }

    #[test]
    fn active_section_defaults_to_general() {
        assert_eq!(active_section(), SettingsSection::General);
        set_active_section(SettingsSection::Proxy);
        assert_eq!(active_section(), SettingsSection::Proxy);
        set_active_section(SettingsSection::General);
    }
}
