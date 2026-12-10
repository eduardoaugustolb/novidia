use std::cell::RefCell;
use std::collections::BTreeMap;
use std::time::{SystemTime, UNIX_EPOCH};

use gpui::prelude::*;
use gpui::{Context, Div, Rgba, SharedString, StatefulInteractiveElement, div, px, uniform_list};

use crate::api::models::UsageEntry;
use crate::app::Playground;
use crate::theme::{ThemeMode, mode, palette, radius, solid, type_size};
use crate::ui::layout::{PAGE_PAD_X, PAGE_PAD_Y, SECTION_GAP};
use crate::ui::widgets::{
    Tone, badge, button_small, bytes, cell, duration_ms, metric, number, panel, percent,
    table_header, table_row,
};

/// Paleta ativa (respeita a troca de tema em runtime).
fn pal() -> &'static crate::theme::Palette {
    palette()
}

/// Abas do painel Proxy, na ordem do dashboard original.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ProxyTab {
    Activity,
    Telemetry,
    Resources,
    Tools,
    Profiles,
    Models,
    Logs,
    Config,
    Orchestrator,
    Benchmarks,
    Harness,
}

impl ProxyTab {
    pub const ALL: [ProxyTab; 11] = [
        ProxyTab::Activity,
        ProxyTab::Telemetry,
        ProxyTab::Resources,
        ProxyTab::Tools,
        ProxyTab::Profiles,
        ProxyTab::Models,
        ProxyTab::Logs,
        ProxyTab::Config,
        ProxyTab::Orchestrator,
        ProxyTab::Benchmarks,
        ProxyTab::Harness,
    ];

    /// Rótulo da aba (pt-BR).
    pub fn label(self) -> &'static str {
        match self {
            ProxyTab::Activity => "Atividade",
            ProxyTab::Telemetry => "Telemetria",
            ProxyTab::Resources => "Recursos",
            ProxyTab::Tools => "Ferramentas",
            ProxyTab::Profiles => "Perfis",
            ProxyTab::Models => "Modelos",
            ProxyTab::Logs => "Logs",
            ProxyTab::Config => "Configurações",
            ProxyTab::Orchestrator => "Orquestrador",
            ProxyTab::Benchmarks => "Benchmarks",
            ProxyTab::Harness => "Harness",
        }
    }
}

thread_local! {
    /// Aba ativa do painel Proxy. O gpUI renderiza na thread principal, então
    /// um `thread_local!` é suficiente para o estado de apresentação.
    static ACTIVE_TAB: RefCell<ProxyTab> = const { RefCell::new(ProxyTab::Activity) };
}

/// Lê a aba ativa do painel Proxy.
fn active_tab() -> ProxyTab {
    ACTIVE_TAB.with(|cell| *cell.borrow())
}

/// Define a aba ativa do painel Proxy.
fn set_active_tab(tab: ProxyTab) {
    ACTIVE_TAB.with(|cell| *cell.borrow_mut() = tab);
}

/// Painel Proxy completo: header com tab strip (abas de 13px com barra ativa
/// azul de 2px, estilo dsh) e o conteúdo da aba ativa rolável.
pub fn proxy_panel(app: &Playground, cx: &mut Context<Playground>) -> Div {
    div()
        .flex()
        .flex_col()
        .size_full()
        .min_w_0()
        .child(proxy_header(app, cx))
        .child(
            div()
                .id("proxy-content")
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .px(px(PAGE_PAD_X))
                .py(px(PAGE_PAD_Y))
                .child(proxy_content(app, cx)),
        )
}

/// Header do painel Proxy: título, botão sidebar, subtítulo e tab strip rolável.
fn proxy_header(app: &Playground, cx: &mut Context<Playground>) -> Div {
    let active = active_tab();
    let mut strip = div()
        .id("proxy-tab-strip")
        .flex()
        .items_center()
        .gap(px(2.))
        .overflow_x_scroll();
    for tab in ProxyTab::ALL {
        let is_active = tab == active;
        strip = strip.child(
            div()
                .id(SharedString::from(format!("proxy-tab-{:?}", tab)))
                .cursor_pointer()
                .flex()
                .items_center()
                .flex_none()
                .whitespace_nowrap()
                .h(px(32.))
                .px(px(10.))
                .rounded_t(px(radius::SM))
                .text_size(px(type_size::TABS))
                .line_height(px(16.))
                .font_weight(gpui::FontWeight::MEDIUM)
                .text_color(if is_active {
                    pal().label_primary
                } else {
                    pal().label_tertiary
                })
                .border_b_2()
                .border_color(if is_active {
                    pal().state_business_primary
                } else {
                    crate::theme::transparent(0x00000000)
                })
                .hover(|style| {
                    style
                        .bg(pal().interactive_bg_hover)
                        .text_color(pal().label_primary)
                })
                .active(|style| style.bg(pal().interactive_bg_active))
                .on_click(cx.listener(move |_app, _event, _window, cx| {
                    set_active_tab(tab);
                    cx.notify();
                }))
                .child(tab.label()),
        );
    }

    let show_sidebar_btn = app.layout.is_collapsed() || app.layout.is_narrow();
    div()
        .flex()
        .flex_col()
        .gap(px(8.))
        .px(px(PAGE_PAD_X))
        .pt(px(14.))
        .border_b_1()
        .border_color(pal().border_l1)
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(10.))
                .when(show_sidebar_btn, |this| {
                    this.child(crate::ui::shell::sidebar_toggle_button(app, cx))
                })
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(2.))
                        .min_w_0()
                        .child(
                            div()
                                .text_lg()
                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                .text_color(pal().label_primary)
                                .child("Backend"),
                        )
                        .child(
                            div()
                                .truncate()
                                .text_sm()
                                .text_color(pal().label_caption)
                                .child(
                                    "Atividade, telemetria, recursos, orquestrador e modelos.",
                                ),
                        ),
                ),
        )
        .child(strip)
}

/// Conteúdo da aba ativa do painel Backend.
fn proxy_content(app: &Playground, cx: &mut Context<Playground>) -> gpui::AnyElement {
    use gpui::{Animation, AnimationExt};
    let tab = active_tab();
    let content = match tab {
        ProxyTab::Activity => overview(app, cx),
        ProxyTab::Telemetry => telemetry(app),
        ProxyTab::Resources => resources(app, cx),
        ProxyTab::Tools => tools(app),
        ProxyTab::Profiles => profiles(app, cx),
        ProxyTab::Models => models(app),
        ProxyTab::Logs => logs(app),
        ProxyTab::Config => config(app),
        ProxyTab::Orchestrator => orchestrator(app, cx),
        ProxyTab::Benchmarks => benchmarks(app),
        ProxyTab::Harness => crate::ui::harness::render(app, cx),
    };
    div()
        .flex_1()
        .min_h_0()
        .child(content)
        .with_animation(
            ("proxy-tab-enter", tab as usize),
            Animation::new(crate::ui::motion::DURATION_FAST)
                .with_easing(crate::ui::motion::ease_out_emil),
            |el, delta| el.opacity(delta),
        )
        .into_any_element()
}

/// Painel real de Plugins e Extensões do harness (`ui-plugin-manager`):
/// exibe bundles carregados (Skills, Servidores MCP e Ferramentas) e permite
/// criar ou importar novas skills locais em `.novidia/skills`.
pub fn plugins_panel(
    app: &Playground,
    window: &gpui::Window,
    cx: &mut Context<Playground>,
) -> gpui::Stateful<Div> {
    use gpui::{Animation, AnimationExt};
    let p = pal();
    let skills_count = app.harness_skills.as_ref().map(|v| v.len()).unwrap_or(0);
    let servers_count = app.harness_servers.as_ref().map(|v| v.len()).unwrap_or(0);
    let tools_count = app.harness_tools.as_ref().map(|v| v.len()).unwrap_or(0);
    let total = skills_count + servers_count + tools_count;

    let summary = metrics_row(vec![
        metric("Bundles ativos", number(total as i64)),
        metric("Skills", number(skills_count as i64)),
        metric("Servidores MCP", number(servers_count as i64)),
        metric("Ferramentas", number(tools_count as i64)),
    ]);

    let install_card = if app.skill_form_open {
        Some(
            skill_install_form(app, window, cx).with_animation(
                "skill-install-form-enter",
                Animation::new(crate::ui::motion::DURATION_NORMAL)
                    .with_easing(crate::ui::motion::ease_out_emil),
                |el, delta| el.opacity(delta),
            ),
        )
    } else {
        None
    };

    let body: gpui::AnyElement = if !app.host_online
        && app.harness_skills.is_none()
        && app.harness_servers.is_none()
        && app.harness_tools.is_none()
    {
        panel(
            "Bundles do harness",
            Some("Conecte ao host local para listar extensões instaladas".into()),
            div()
                .flex()
                .flex_col()
                .gap(px(6.))
                .py(px(8.))
                .child(
                    div()
                        .text_sm()
                        .text_color(p.label_secondary)
                        .child("Host local offline."),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(p.label_caption)
                        .child("Inicie o host local para listar servidores MCP e catálogo de ferramentas."),
                ),
        )
        .into_any_element()
    } else {
        crate::ui::harness::render(app, cx).into_any_element()
    };

    div()
        .id("plugins-scroll")
        .flex()
        .flex_col()
        .gap(px(SECTION_GAP))
        .size_full()
        .min_h_0()
        .overflow_y_scroll()
        .px(px(PAGE_PAD_X))
        .py(px(PAGE_PAD_Y))
        .child(summary)
        .when_some(install_card, |this, card| this.child(card))
        .child(body)
}

fn skill_install_form(
    app: &Playground,
    window: &gpui::Window,
    cx: &mut Context<Playground>,
) -> Div {
    use crate::theme::alpha_of;
    use crate::ui::widgets::{button, radio_dot};
    let p = pal();
    let name_focused = app.skill_name_focus.is_focused(window);
    let desc_focused = app.skill_desc_focus.is_focused(window);
    let body_focused = app.skill_body_focus.is_focused(window);

    let name_input = div()
        .id("skill-name-input")
        .flex_1()
        .min_w_0()
        .h(px(36.))
        .px(px(12.))
        .flex()
        .items_center()
        .rounded(px(radius::MD))
        .bg(p.bg_layer_1)
        .border_1()
        .border_color(if name_focused {
            p.state_business_primary
        } else {
            p.border_l3
        })
        .text_sm()
        .text_color(if app.skill_name_input.is_empty() {
            p.label_caption
        } else {
            p.label_primary
        })
        .cursor_text()
        .track_focus(&app.skill_name_focus.clone())
        .on_click(cx.listener(|app, _event, window, _cx| {
            app.skill_name_focus.focus(window);
        }))
        .on_key_down(cx.listener(|app, event: &gpui::KeyDownEvent, _window, cx| {
            match event.keystroke.key.as_str() {
                "backspace" => {
                    app.skill_name_input.pop();
                    app.skill_form_error = None;
                    cx.stop_propagation();
                    cx.notify();
                }
                _ => {
                    if let Some(ch) = crate::ui::composer::key_to_char(event) {
                        app.skill_name_input.push(ch);
                        app.skill_form_error = None;
                        cx.stop_propagation();
                        cx.notify();
                    }
                }
            }
        }))
        .child(if app.skill_name_input.is_empty() {
            "Nome da skill (ex.: revisar-pr)".to_string()
        } else {
            app.skill_name_input.clone()
        });

    let desc_input = div()
        .id("skill-desc-input")
        .flex_1()
        .min_w_0()
        .h(px(36.))
        .px(px(12.))
        .flex()
        .items_center()
        .rounded(px(radius::MD))
        .bg(p.bg_layer_1)
        .border_1()
        .border_color(if desc_focused {
            p.state_business_primary
        } else {
            p.border_l3
        })
        .text_sm()
        .text_color(if app.skill_desc_input.is_empty() {
            p.label_caption
        } else {
            p.label_primary
        })
        .cursor_text()
        .track_focus(&app.skill_desc_focus.clone())
        .on_click(cx.listener(|app, _event, window, _cx| {
            app.skill_desc_focus.focus(window);
        }))
        .on_key_down(cx.listener(|app, event: &gpui::KeyDownEvent, _window, cx| {
            match event.keystroke.key.as_str() {
                "backspace" => {
                    app.skill_desc_input.pop();
                    app.skill_form_error = None;
                    cx.stop_propagation();
                    cx.notify();
                }
                _ => {
                    if let Some(ch) = crate::ui::composer::key_to_char(event) {
                        app.skill_desc_input.push(ch);
                        app.skill_form_error = None;
                        cx.stop_propagation();
                        cx.notify();
                    }
                }
            }
        }))
        .child(if app.skill_desc_input.is_empty() {
            "Quando o agente deve usar esta skill?".to_string()
        } else {
            app.skill_desc_input.clone()
        });

    let body_input = div()
        .id("skill-body-input")
        .w_full()
        .min_h(px(72.))
        .px(px(12.))
        .py(px(8.))
        .rounded(px(radius::MD))
        .bg(p.bg_layer_1)
        .border_1()
        .border_color(if body_focused {
            p.state_business_primary
        } else {
            p.border_l3
        })
        .text_sm()
        .text_color(if app.skill_body_input.is_empty() {
            p.label_caption
        } else {
            p.label_primary
        })
        .cursor_text()
        .track_focus(&app.skill_body_focus.clone())
        .on_click(cx.listener(|app, _event, window, _cx| {
            app.skill_body_focus.focus(window);
        }))
        .on_key_down(cx.listener(|app, event: &gpui::KeyDownEvent, _window, cx| {
            match event.keystroke.key.as_str() {
                "backspace" => {
                    app.skill_body_input.pop();
                    cx.stop_propagation();
                    cx.notify();
                }
                "enter" | "return" => {
                    app.skill_body_input.push('\n');
                    cx.stop_propagation();
                    cx.notify();
                }
                _ => {
                    if let Some(ch) = crate::ui::composer::key_to_char(event) {
                        app.skill_body_input.push(ch);
                        cx.stop_propagation();
                        cx.notify();
                    }
                }
            }
        }))
        .child(if app.skill_body_input.is_empty() {
            "Instruções em Markdown (opcional — gera SKILL.md automaticamente)".to_string()
        } else {
            app.skill_body_input.clone()
        });

    let scope_row = div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap(px(8.))
        .child(
            div()
                .id("skill-scope-project")
                .cursor_pointer()
                .flex()
                .items_center()
                .gap(px(8.))
                .px(px(10.))
                .py(px(7.))
                .rounded(px(radius::MD))
                .bg(if app.skill_scope_project {
                    alpha_of(p.state_business_primary, 0.12)
                } else {
                    p.bg_layer_1
                })
                .border_1()
                .border_color(if app.skill_scope_project {
                    p.state_business_primary
                } else {
                    p.border_l2
                })
                .on_click(cx.listener(|app, _event, _window, cx| {
                    app.skill_scope_project = true;
                    cx.notify();
                }))
                .child(radio_dot(app.skill_scope_project))
                .child(div().text_xs().text_color(p.label_primary).child("Projeto (.novidia/skills)")),
        )
        .child(
            div()
                .id("skill-scope-global")
                .cursor_pointer()
                .flex()
                .items_center()
                .gap(px(8.))
                .px(px(10.))
                .py(px(7.))
                .rounded(px(radius::MD))
                .bg(if !app.skill_scope_project {
                    alpha_of(p.state_business_primary, 0.12)
                } else {
                    p.bg_layer_1
                })
                .border_1()
                .border_color(if !app.skill_scope_project {
                    p.state_business_primary
                } else {
                    p.border_l2
                })
                .on_click(cx.listener(|app, _event, _window, cx| {
                    app.skill_scope_project = false;
                    cx.notify();
                }))
                .child(radio_dot(!app.skill_scope_project))
                .child(div().text_xs().text_color(p.label_primary).child("Global (~/.novidia/skills)")),
        );

    panel(
        "Instalar nova skill",
        Some("Cria um pacote SKILL.md pronto para uso pelo agente".into()),
        div()
            .flex()
            .flex_col()
            .gap(px(10.))
            .child(div().flex().gap(px(8.)).child(name_input).child(desc_input))
            .child(body_input)
            .child(scope_row)
            .when_some(app.skill_form_error.clone(), |el, err| {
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
            })
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(button(
                        "Instalar skill",
                        true,
                        cx.listener(|app, _event, _window, cx| {
                            app.install_skill_from_form(cx);
                        }),
                    ))
                    .child(button(
                        "Importar pasta…",
                        false,
                        cx.listener(|app, _event, _window, cx| {
                            app.import_skill_folder(cx);
                        }),
                    ))
                    .child(button(
                        "Cancelar",
                        false,
                        cx.listener(|app, _event, _window, cx| {
                            app.skill_form_open = false;
                            app.skill_form_error = None;
                            cx.notify();
                        }),
                    )),
            ),
    )
}

fn empty(message: impl Into<SharedString>) -> Div {
    div()
        .py(px(12.))
        .text_sm()
        .text_color(pal().label_caption)
        .child(message.into())
}

fn metrics_row(items: Vec<Div>) -> Div {
    div()
        .flex()
        .flex_wrap()
        .gap(px(16.))
        .p(px(16.))
        .rounded(px(radius::XL))
        .border_1()
        .border_color(pal().border_l4)
        .bg(pal().card_fill)
        .children(items)
}

// ---------------------------------------------------------------- Atividade

/// Converte dias desde 1970-01-01 para `(ano, mês 1..=12, dia 1..=31)` (algoritmo de Howard Hinnant).
pub fn civil_from_days(z: i64) -> (i32, u32, u32) {
    let z = z + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = mp + if mp < 10 { 3 } else { -9 };
    let year = y + if m <= 2 { 1 } else { 0 };
    (year as i32, m as u32, d as u32)
}

/// Dia da semana (`0 = Seg .. 6 = Dom`) para um índice de dias desde 1970-01-01 (quinta-feira).
pub fn weekday_mon0(days_since_epoch: i64) -> usize {
    (days_since_epoch + 3).rem_euclid(7) as usize
}

fn format_ymd(days_since_epoch: i64) -> String {
    let (y, m, d) = civil_from_days(days_since_epoch);
    format!("{y:04}-{m:02}-{d:02}")
}

fn month_short_pt(month: u32) -> &'static str {
    match month {
        1 => "Jan",
        2 => "Fev",
        3 => "Mar",
        4 => "Abr",
        5 => "Mai",
        6 => "Jun",
        7 => "Jul",
        8 => "Ago",
        9 => "Set",
        10 => "Out",
        11 => "Nov",
        _ => "Dez",
    }
}

fn heatmap_cell_color(level: u8) -> Rgba {
    if mode() == ThemeMode::Light {
        match level {
            0 => solid(0xECE5D8),
            1 => solid(0xF6D9BA),
            2 => solid(0xEEB77D),
            3 => solid(0xDF8F44),
            _ => solid(0xC26D22),
        }
    } else {
        match level {
            0 => solid(0x1A1A20),
            1 => solid(0x3A2E21),
            2 => solid(0x6B4C2B),
            3 => solid(0xA87139),
            _ => solid(0xE89B4F),
        }
    }
}

fn heatmap_level(value: i64, max_value: i64) -> u8 {
    if value <= 0 || max_value <= 0 {
        return 0;
    }
    let ratio = value as f64 / max_value as f64;
    if ratio <= 0.25 {
        1
    } else if ratio <= 0.50 {
        2
    } else if ratio <= 0.75 {
        3
    } else {
        4
    }
}

fn build_usage_heatmap_grid(entries: &[UsageEntry], today_days: i64) -> (Vec<Vec<(String, i64, i64, bool)>>, Vec<(usize, &'static str)>) {
    let mut by_day: BTreeMap<String, (i64, i64)> = BTreeMap::new();
    for entry in entries {
        let day = entry.day.trim();
        if day.is_empty() {
            continue;
        }
        let slot = by_day.entry(day.to_string()).or_insert((0, 0));
        slot.0 += entry.calls.max(0);
        slot.1 += entry.tokens.max(0);
    }

    let today_wd = weekday_mon0(today_days) as i64;
    let last_col_monday = today_days - today_wd;
    let start_monday = last_col_monday - 52 * 7;

    let mut cols: Vec<Vec<(String, i64, i64, bool)>> = Vec::with_capacity(53);
    let mut month_labels: Vec<(usize, &'static str)> = Vec::new();
    let mut prev_month = 0u32;
    let mut last_label_col: Option<usize> = None;

    for col_idx in 0..53usize {
        let col_monday = start_monday + (col_idx as i64) * 7;
        let (_, m, _) = civil_from_days(col_monday);
        if m != prev_month {
            prev_month = m;
            if last_label_col.is_none_or(|prev| col_idx >= prev + 3) {
                month_labels.push((col_idx, month_short_pt(m)));
                last_label_col = Some(col_idx);
            }
        }
        let mut week = Vec::with_capacity(7);
        for row_idx in 0..7usize {
            let day_num = col_monday + row_idx as i64;
            let is_future = day_num > today_days;
            let date_str = format_ymd(day_num);
            let (calls, tokens) = by_day.get(&date_str).copied().unwrap_or((0, 0));
            week.push((date_str, calls, tokens, is_future));
        }
        cols.push(week);
    }

    (cols, month_labels)
}

fn overview(app: &Playground, cx: &mut Context<Playground>) -> Div {
    let Some(state) = &app.state else {
        return empty("Conectando ao backend…");
    };

    let usage: Vec<UsageEntry> = state.usage.clone();
    let scoped: Vec<UsageEntry> = match &app.scope {
        Some(scope) => usage
            .iter()
            .filter(|entry| entry.account.as_deref() == Some(scope.as_str()))
            .cloned()
            .collect(),
        None => usage,
    };
    let tokens: i64 = scoped.iter().map(|entry| entry.tokens).sum();
    let calls: i64 = scoped.iter().map(|entry| entry.calls).sum();
    let longest: i64 = scoped.iter().map(|entry| entry.longest).max().unwrap_or(0);
    let active_days = scoped
        .iter()
        .filter(|entry| entry.calls > 0 || entry.tokens > 0)
        .map(|entry| entry.day.clone())
        .collect::<std::collections::BTreeSet<_>>()
        .len();

    let use_tokens = app.heatmap_metric_tokens;
    let p = pal();

    // Controles de métrica (Gerações | Tokens) e escopo de conexão
    let mut scope_pills = div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap(px(4.))
        .child(scope_pill("Todas", app.scope.is_none(), None, cx));
    for account in state.accounts.iter().take(6) {
        let active = app.scope.as_deref() == Some(account.id.as_str());
        scope_pills = scope_pills.child(scope_pill(
            account.id.clone(),
            active,
            Some(account.id.clone()),
            cx,
        ));
    }

    let metric_toggle = div()
        .flex()
        .items_center()
        .gap(px(2.))
        .p(px(2.))
        .rounded(px(8.))
        .bg(p.bg_layer_2)
        .border_1()
        .border_color(p.border_l1)
        .child(metric_toggle_btn("Gerações", !use_tokens, false, cx))
        .child(metric_toggle_btn("Tokens", use_tokens, true, cx));

    let toolbar = div()
        .flex()
        .flex_wrap()
        .items_center()
        .justify_between()
        .gap(px(12.))
        .child(scope_pills)
        .child(metric_toggle);

    let summary = metrics_row(vec![
        metric("Tokens registrados", number(tokens)),
        metric("Gerações concluídas", number(calls)),
        metric(
            "Geração mais longa",
            if calls > 0 {
                format!("{:.1} s", longest as f64 / 1000.0)
            } else {
                "—".to_string()
            },
        ),
        metric("Dias com atividade", number(active_days as i64)),
    ]);

    // Heatmap nativo 53×7 estilo GitHub Stats
    let today_days = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| (d.as_secs() / 86_400) as i64)
        .unwrap_or(20_794);
    let (grid_cols, month_labels) = build_usage_heatmap_grid(&scoped, today_days);
    let max_val = grid_cols
        .iter()
        .flatten()
        .filter(|(_, _, _, future)| !future)
        .map(|(_, c, t, _)| if use_tokens { *t } else { *c })
        .max()
        .unwrap_or(0);

    let cell_px = 11.0_f32;
    let gap_px = 3.0_f32;
    let col_pitch = cell_px + gap_px;

    let month_header = div()
        .relative()
        .h(px(16.))
        .ml(px(28.))
        .w(px(53.0 * col_pitch))
        .children(month_labels.into_iter().map(|(col_idx, label)| {
            div()
                .absolute()
                .left(px(col_idx as f32 * col_pitch))
                .top_0()
                .text_size(px(10.5))
                .text_color(p.label_caption)
                .child(label)
        }));

    let weekday_labels = div()
        .flex()
        .flex_col()
        .gap(px(gap_px))
        .w(px(24.))
        .flex_none()
        .children((0..7usize).map(|row| {
            let txt = match row {
                0 => "Seg",
                2 => "Qua",
                4 => "Sex",
                _ => "",
            };
            div()
                .h(px(cell_px))
                .flex()
                .items_center()
                .text_size(px(9.5))
                .text_color(p.label_caption)
                .child(txt)
        }));

    let selected_day = app.selected_heatmap_day.as_deref();
    let mut selected_info: Option<(String, i64, i64)> = None;

    let columns_el = div()
        .flex()
        .items_start()
        .gap(px(gap_px))
        .children(grid_cols.into_iter().enumerate().map(|(c_idx, week)| {
            div()
                .flex()
                .flex_col()
                .gap(px(gap_px))
                .children(week.into_iter().enumerate().map(|(r_idx, (date_str, day_calls, day_tokens, is_future))| {
                    if is_future {
                        return div()
                            .size(px(cell_px))
                            .opacity(0.)
                            .into_any_element();
                    }
                    let val = if use_tokens { day_tokens } else { day_calls };
                    let level = heatmap_level(val, max_val);
                    let is_selected = selected_day == Some(date_str.as_str());
                    if is_selected {
                        selected_info = Some((date_str.clone(), day_calls, day_tokens));
                    }
                    let click_date = date_str.clone();
                    div()
                        .id(SharedString::from(format!("hm-cell-{c_idx}-{r_idx}")))
                        .cursor_pointer()
                        .size(px(cell_px))
                        .rounded(px(2.5))
                        .bg(heatmap_cell_color(level))
                        .border_1()
                        .border_color(if is_selected {
                            p.brand_primary
                        } else {
                            Rgba { a: 0., ..p.bg_base }
                        })
                        .hover(|style| style.border_color(palette().label_secondary))
                        .on_click(cx.listener(move |app, _event, _window, cx| {
                            if app.selected_heatmap_day.as_deref() == Some(click_date.as_str()) {
                                app.selected_heatmap_day = None;
                            } else {
                                app.selected_heatmap_day = Some(click_date.clone());
                            }
                            cx.notify();
                        }))
                        .into_any_element()
                }))
        }));

    let footer_left = if let Some((date_str, c, t)) = selected_info {
        format!("{date_str} · {} gerações / {} tokens", number(c), number(t))
    } else {
        format!(
            "Clique em um dia para inspecionar · {} gerações / {} tokens",
            number(calls),
            number(tokens)
        )
    };

    let legend = div()
        .flex()
        .items_center()
        .gap(px(4.))
        .child(div().text_size(px(10.5)).text_color(p.label_caption).child("Menos"))
        .children((0..=4u8).map(|lvl| {
            div()
                .size(px(10.))
                .rounded(px(2.))
                .bg(heatmap_cell_color(lvl))
        }))
        .child(div().text_size(px(10.5)).text_color(p.label_caption).child("Mais"));

    let heatmap_card = panel(
        "Atividade nos últimos 12 meses",
        Some(
            if use_tokens {
                "Distribuição diária de tokens".into()
            } else {
                "Distribuição diária de gerações".into()
            },
        ),
        div()
            .flex()
            .flex_col()
            .gap(px(10.))
            .child(
                div()
                    .id("activity-heatmap-scroll")
                    .w_full()
                    .overflow_x_scroll()
                    .pb(px(4.))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(4.))
                            .child(month_header)
                            .child(
                                div()
                                    .flex()
                                    .items_start()
                                    .gap(px(4.))
                                    .child(weekday_labels)
                                    .child(columns_el),
                            ),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .justify_between()
                    .gap(px(8.))
                    .pt(px(4.))
                    .border_t_1()
                    .border_color(p.border_l1)
                    .child(
                        div()
                            .font_family("monospace")
                            .text_size(px(11.5))
                            .text_color(p.label_secondary)
                            .child(footer_left),
                    )
                    .child(legend),
            ),
    );

    let in_flight = state
        .accounts
        .iter()
        .map(|account| account.in_flight)
        .sum::<i64>();
    let available = state
        .accounts
        .iter()
        .filter(|account| account.available.unwrap_or(false))
        .count();

    let pool = panel(
        "Rodízio de conexões",
        Some(
            format!(
                "{} conexões · {} na fila",
                state.accounts.len(),
                state.queued
            )
            .into(),
        ),
        div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .children(state.accounts.iter().take(12).map(|account| {
                let tone = if account.in_flight > 0 {
                    Tone::Busy
                } else if account.available.unwrap_or(false) {
                    Tone::Ready
                } else {
                    Tone::Waiting
                };
                let state_label = if account.in_flight > 0 {
                    format!("{} em uso", number(account.in_flight))
                } else if account.available.unwrap_or(false) {
                    "Livre".to_string()
                } else {
                    "Em espera".to_string()
                };
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(12.))
                    .px(px(10.))
                    .py(px(8.))
                    .rounded(px(radius::SM))
                    .bg(pal().bg_layer_2)
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(2.))
                            .child(
                                div()
                                    .text_sm()
                                    .font_weight(gpui::FontWeight::MEDIUM)
                                    .text_color(pal().label_primary)
                                    .child(account.id.clone()),
                            )
                            .child(div().text_xs().text_color(pal().label_caption).child(
                                if account.is_api() {
                                    "API NVIDIA".to_string()
                                } else {
                                    "Playground".to_string()
                                },
                            )),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .when_some(account.latency_ms, |this, ms| {
                                this.child(
                                    div()
                                        .font_family("monospace")
                                        .text_xs()
                                        .text_color(pal().label_caption)
                                        .child(duration_ms(ms)),
                                )
                            })
                            .child(badge(state_label, tone)),
                    )
            }))
            .when(state.accounts.is_empty(), |this| {
                this.child(empty("Nenhuma conexão configurada."))
            })
            .child(
                div()
                    .flex()
                    .gap(px(16.))
                    .pt(px(8.))
                    .child(metric("Requisições ativas", number(in_flight)))
                    .child(metric("Conexões com vaga", number(available as i64))),
            ),
    );

    div()
        .flex()
        .flex_col()
        .gap(px(SECTION_GAP))
        .child(toolbar)
        .child(summary)
        .child(heatmap_card)
        .child(pool)
}

fn scope_pill(
    label: impl Into<SharedString>,
    active: bool,
    value: Option<String>,
    cx: &mut Context<Playground>,
) -> gpui::Stateful<Div> {
    let p = pal();
    let label_s: SharedString = label.into();
    div()
        .id(SharedString::from(format!("activity-scope-{}", label_s)))
        .cursor_pointer()
        .h(px(28.))
        .px(px(10.))
        .flex()
        .items_center()
        .rounded(px(8.))
        .bg(if active { p.bg_layer_2 } else { p.card_fill })
        .border_1()
        .border_color(if active { p.border_l3 } else { p.border_l1 })
        .text_xs()
        .font_weight(if active {
            gpui::FontWeight::SEMIBOLD
        } else {
            gpui::FontWeight::NORMAL
        })
        .text_color(if active {
            p.label_primary
        } else {
            p.label_secondary
        })
        .hover(|style| style.bg(pal().interactive_bg_hover))
        .on_click(cx.listener(move |app, _event, _window, cx| {
            app.scope = value.clone();
            cx.notify();
        }))
        .child(label_s)
}

fn metric_toggle_btn(
    label: &'static str,
    active: bool,
    tokens_mode: bool,
    cx: &mut Context<Playground>,
) -> gpui::Stateful<Div> {
    let p = pal();
    div()
        .id(SharedString::from(format!("activity-metric-{}", label)))
        .cursor_pointer()
        .h(px(24.))
        .px(px(10.))
        .flex()
        .items_center()
        .rounded(px(6.))
        .bg(if active {
            p.bg_layer_3
        } else {
            Rgba { a: 0., ..p.bg_layer_2 }
        })
        .text_xs()
        .font_weight(gpui::FontWeight::MEDIUM)
        .text_color(if active {
            p.label_primary
        } else {
            p.label_tertiary
        })
        .hover(|style| style.text_color(pal().label_primary))
        .on_click(cx.listener(move |app, _event, _window, cx| {
            app.heatmap_metric_tokens = tokens_mode;
            cx.notify();
        }))
        .child(label)
}

// -------------------------------------------------------------- Telemetria

fn telemetry(app: &Playground) -> Div {
    let Some(telemetry) = &app.telemetry else {
        return empty("Consultando telemetria…");
    };
    let totals = &telemetry.totals;

    let summary = metrics_row(vec![
        metric("Tokens consumidos", number(totals.input_tokens)),
        metric("Tokens gerados", number(totals.output_tokens)),
        metric("Total", number(totals.total_tokens)),
        metric("Requisições", number(totals.events)),
        metric("Tempo em geração", duration_ms(totals.duration_ms)),
    ]);

    let rows = telemetry.models.iter().map(|model| {
        table_row(vec![
            cell(model.model.clone()),
            cell(number(model.input_tokens)),
            cell(number(model.output_tokens)),
            cell(number(model.tool_calls)),
            cell(number(model.skill_calls)),
            cell(number(model.mcp_calls)),
            cell(duration_ms(model.duration_ms)),
        ])
    });

    let table = panel(
        "Por modelo",
        Some("Consumo, categorias e tempo.".into()),
        div()
            .flex()
            .flex_col()
            .child(table_header(vec![
                "Modelo",
                "Consumidos",
                "Gerados",
                "Tools",
                "Skills",
                "MCPs",
                "Tempo",
            ]))
            .children(rows),
    );

    div()
        .flex()
        .flex_col()
        .gap(px(14.))
        .child(summary)
        .child(table)
}

// --------------------------------------------------------------- Recursos

fn resources(app: &Playground, cx: &mut Context<Playground>) -> Div {
    let Some(resources) = &app.resources else {
        return empty("Coletando CPU e memória…");
    };
    let summary = &resources.summary;
    let host = &resources.host;
    let p = pal();

    let cards = metrics_row(vec![
        metric("RAM do backend (PSS)", bytes(summary.pss_bytes)),
        metric("CPU do backend", percent(summary.cpu_pct)),
        metric(
            "RAM da máquina",
            format!(
                "{} / {}",
                bytes(host.ram.used_bytes),
                bytes(host.ram.total_bytes)
            ),
        ),
        metric("CPU da máquina", percent(host.cpu_pct)),
        metric(
            "Processos · threads",
            format!("{} · {}", summary.process_count, summary.thread_count),
        ),
    ]);

    let ram_pct = host.ram.used_pct.clamp(0.0, 100.0);
    let ram_bar = panel(
        "Memória do host",
        Some(
            format!(
                "{} usados de {} ({}) · Swap {}",
                bytes(host.ram.used_bytes),
                bytes(host.ram.total_bytes),
                percent(ram_pct),
                bytes(host.ram.swap_used_bytes)
            )
            .into(),
        ),
        div()
            .flex()
            .flex_col()
            .gap(px(10.))
            .child(
                div()
                    .w_full()
                    .h(px(8.))
                    .rounded_full()
                    .bg(p.bg_layer_3)
                    .overflow_hidden()
                    .child(
                        div()
                            .h_full()
                            .w(gpui::relative((ram_pct as f32 / 100.0).clamp(0.01, 1.0)))
                            .rounded_full()
                            .bg(if ram_pct >= 85.0 {
                                p.state_error
                            } else if ram_pct >= 65.0 {
                                p.state_warn
                            } else {
                                p.state_business_primary
                            }),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .text_xs()
                    .text_color(p.label_caption)
                    .child(format!(
                        "Pico PSS: {} · Pico CPU: {}",
                        bytes(resources.peaks.max_pss_bytes),
                        percent(resources.peaks.max_cpu_pct)
                    ))
                    .child(button_small(
                        "Zerar picos",
                        false,
                        cx.listener(|app, _event, _window, cx| {
                            app.reset_peaks(cx);
                        }),
                    )),
            ),
    );

    let per_core_panel = if !host.per_core.is_empty() {
        Some(panel(
            "Uso por núcleo de CPU",
            Some(format!("{} núcleos detectados", host.per_core.len()).into()),
            div()
                .flex()
                .flex_wrap()
                .gap(px(10.))
                .children(host.per_core.iter().map(|core| {
                    let pct = core.used_pct.clamp(0.0, 100.0);
                    let bar_color = if pct >= 85.0 {
                        p.state_error
                    } else if pct >= 60.0 {
                        p.state_warn
                    } else {
                        p.state_business_primary
                    };
                    div()
                        .w(px(136.))
                        .flex()
                        .flex_col()
                        .gap(px(4.))
                        .p(px(8.))
                        .rounded(px(radius::SM))
                        .bg(p.bg_layer_2)
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .justify_between()
                                .text_xs()
                                .child(
                                    div()
                                        .font_family("monospace")
                                        .text_color(p.label_secondary)
                                        .child(format!("Core {}", core.id)),
                                )
                                .child(
                                    div()
                                        .font_family("monospace")
                                        .text_color(p.label_primary)
                                        .child(percent(pct)),
                                ),
                        )
                        .child(
                            div()
                                .w_full()
                                .h(px(5.))
                                .rounded_full()
                                .bg(p.bg_layer_3)
                                .overflow_hidden()
                                .child(
                                    div()
                                        .h_full()
                                        .w(gpui::relative((pct as f32 / 100.0).clamp(0.02, 1.0)))
                                        .rounded_full()
                                        .bg(bar_color),
                                ),
                        )
                })),
        ))
    } else {
        None
    };

    let components = panel(
        "Componentes",
        Some("Uso por parte do backend.".into()),
        div()
            .flex()
            .flex_col()
            .child(table_header(vec![
                "Componente",
                "Processos",
                "Threads",
                "CPU",
                "PSS",
                "RSS",
            ]))
            .children(resources.components.iter().map(|component| {
                table_row(vec![
                    cell(component.label.clone()),
                    cell(number(component.processes)),
                    cell(number(component.threads)),
                    cell(percent(component.cpu_pct)),
                    cell(bytes(component.pss_bytes)),
                    cell(bytes(component.rss_bytes)),
                ])
            })),
    );

    let processes = panel(
        "Árvore de processos",
        Some("Detalhamento por processo (RSS / PSS).".into()),
        div()
            .flex()
            .flex_col()
            .child(table_header(vec!["Processo", "Comando", "CPU", "PSS", "RSS"]))
            .children(resources.processes.iter().map(|process| {
                table_row(vec![
                    cell(format!("{} · {}", process.role, process.pid)),
                    cell(process.comm.clone()),
                    cell(percent(process.cpu_pct)),
                    cell(bytes(process.pss_bytes)),
                    cell(bytes(process.rss_bytes)),
                ])
            })),
    );

    div()
        .flex()
        .flex_col()
        .gap(px(SECTION_GAP))
        .child(cards)
        .child(ram_bar)
        .when_some(per_core_panel, |this, el| this.child(el))
        .child(components)
        .child(processes)
}

// ------------------------------------------------------------- Ferramentas

fn tools(app: &Playground) -> Div {
    let Some(telemetry) = &app.telemetry else {
        return empty("Consultando índices de uso…");
    };

    let index = |kind: &str, title: &str| {
        panel(
            title.to_string(),
            None,
            div().flex().flex_col().gap(px(6.)).children(
                telemetry
                    .items
                    .iter()
                    .filter(|item| item.kind == kind)
                    .map(|item| {
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px(12.))
                            .px(px(10.))
                            .py(px(7.))
                            .rounded(px(radius::SM))
                            .bg(pal().bg_layer_2)
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .child(
                                        div()
                                            .text_sm()
                                            .text_color(pal().label_primary)
                                            .child(item.name.clone()),
                                    )
                                    .child(div().text_xs().text_color(pal().label_caption).child(
                                        format!(
                                            "{} tokens · {} por uso",
                                            number(item.tokens),
                                            duration_ms(item.duration_ms / item.calls.max(1))
                                        ),
                                    )),
                            )
                            .child(badge(
                                format!("{} chamadas", number(item.calls)),
                                Tone::Muted,
                            ))
                    }),
            ),
        )
    };

    let runs = panel(
        "Execuções recentes",
        Some("Tempo real de execução por item e modelo.".into()),
        div()
            .flex()
            .flex_col()
            .child(table_header(vec![
                "Quando",
                "Tipo",
                "Nome",
                "Modelo",
                "Duração",
                "Tokens",
            ]))
            .children(telemetry.runs.iter().take(40).map(|run| {
                table_row(vec![
                    cell(run.at.clone()),
                    cell(run.kind.clone()),
                    cell(run.name.clone()),
                    cell(run.model.clone()),
                    cell(duration_ms(run.duration_ms)),
                    cell(number(run.tokens)),
                ])
            })),
    );

    div()
        .flex()
        .flex_col()
        .gap(px(14.))
        .child(index("tool", "Índice de uso de tools"))
        .child(index("mcp", "Índice de uso de MCPs"))
        .child(index("skill", "Skills"))
        .child(runs)
}

// ----------------------------------------------------------------- Perfis

fn profiles(app: &Playground, cx: &mut Context<Playground>) -> Div {
    let Some(state) = &app.state else {
        return empty("Consultando perfis…");
    };

    let rows = state.profiles.iter().map(|profile| {
        let mascot = state
            .mascots
            .iter()
            .find(|mascot| &mascot.id == profile)
            .map(|mascot| mascot.name.clone())
            .unwrap_or_default();
        let id = profile.clone();
        div()
            .flex()
            .items_center()
            .justify_between()
            .gap(px(12.))
            .px(px(12.))
            .py(px(10.))
            .rounded(px(radius::SM))
            .bg(pal().bg_layer_2)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .child(
                        div()
                            .text_sm()
                            .font_weight(gpui::FontWeight::MEDIUM)
                            .text_color(pal().label_primary)
                            .child(profile.clone()),
                    )
                    .child(div().text_xs().text_color(pal().label_caption).child(
                        if mascot.is_empty() {
                            "Perfil do Playground".to_string()
                        } else {
                            mascot
                        },
                    )),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(crate::ui::widgets::button(
                        "Validar",
                        false,
                        cx.listener(move |app, _event, _window, cx| {
                            app.validate_profile(cx, id.clone())
                        }),
                    ))
                    .child(badge("Playground", Tone::Muted)),
            )
    });

    panel(
        "Perfis",
        Some(
            format!(
                "{} no rodízio · {} na fila",
                state.profiles.len(),
                state.queued
            )
            .into(),
        ),
        div().flex().flex_col().gap(px(8.)).children(rows),
    )
}

// ---------------------------------------------------------------- Modelos

fn models(app: &Playground) -> Div {
    if app.models.is_empty() {
        return empty("Carregando modelos…");
    }
    let usage = app
        .state
        .as_ref()
        .map(|state| state.usage.clone())
        .unwrap_or_default();

    panel(
        "Modelos",
        Some("Uso registrado e janela publicada pela NVIDIA.".into()),
        div()
            .flex()
            .flex_col()
            .child(table_header(vec![
                "Modelo",
                "Gerações",
                "Tokens",
                "Contexto",
            ]))
            .children(app.models.iter().map(|model| {
                let calls: i64 = usage
                    .iter()
                    .filter(|entry| entry.model == model.id)
                    .map(|entry| entry.calls)
                    .sum();
                let tokens: i64 = usage
                    .iter()
                    .filter(|entry| entry.model == model.id)
                    .map(|entry| entry.tokens)
                    .sum();
                table_row(vec![
                    cell(model.id.clone()),
                    cell(number(calls)),
                    cell(number(tokens)),
                    cell(match model.context_length {
                        Some(length) => format!("{} tokens", number(length)),
                        None => "—".to_string(),
                    }),
                ])
            })),
    )
}

// ------------------------------------------------------------------- Logs

fn logs(app: &Playground) -> Div {
    let entries: Vec<_> = app.logs.iter().rev().take(150).cloned().collect();
    panel(
        "Logs",
        Some("Operações recentes do proxy.".into()),
        div().flex().flex_col().gap(px(6.)).h(px(420.)).child(
            uniform_list(
                "playground-logs",
                entries.len(),
                move |range, _window, _cx| {
                    let p = pal();
                    range
                        .map(|index| {
                            let entry = &entries[index];
                            div()
                                .flex()
                                .items_center()
                                .gap(px(12.))
                                .px(px(10.))
                                .py(px(6.))
                                .rounded(px(radius::SM))
                                .bg(p.bg_layer_2)
                                .child(
                                    div()
                                        .w(px(180.))
                                        .text_xs()
                                        .text_color(p.label_caption)
                                        .child(entry.at.to_string()),
                                )
                                .child(badge(
                                    match entry.level.as_str() {
                                        "warn" => "Aviso",
                                        "error" => "Erro",
                                        _ => "Info",
                                    },
                                    match entry.level.as_str() {
                                        "warn" => Tone::Waiting,
                                        "error" => Tone::Error,
                                        _ => Tone::Muted,
                                    },
                                ))
                                .child(
                                    div()
                                        .flex_1()
                                        .text_sm()
                                        .text_color(p.label_primary)
                                        .child(entry.message.clone()),
                                )
                        })
                        .collect()
                },
            )
            .size_full(),
        ),
    )
}

// ----------------------------------------------------------- Configurações

fn config(app: &Playground) -> Div {
    let Some(state) = &app.state else {
        return empty("Consultando configuração…");
    };

    let settings = panel(
        "Configuração do proxy",
        Some("Origem, prioridade, fila e limites.".into()),
        div()
            .flex()
            .flex_col()
            .gap(px(10.))
            .children(state.settings.iter().map(|setting| {
                let value = match &setting.value {
                    serde_json::Value::Bool(value) => value.to_string(),
                    serde_json::Value::String(value) => value.clone(),
                    serde_json::Value::Number(value) => value.to_string(),
                    serde_json::Value::Null => "—".to_string(),
                    other => other.to_string(),
                };
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(16.))
                    .px(px(10.))
                    .py(px(8.))
                    .rounded(px(radius::SM))
                    .bg(pal().bg_layer_2)
                    .child(
                        div()
                            .text_sm()
                            .text_color(pal().label_caption)
                            .child(setting.label.clone()),
                    )
                    .child(
                        div()
                            .text_sm()
                            .font_weight(gpui::FontWeight::MEDIUM)
                            .text_color(pal().label_primary)
                            .child(value),
                    )
            })),
    );

    let runtime = panel(
        "Configuração em uso",
        None,
        div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .children(state.configuration.iter().map(|entry| {
                let label = entry.first().cloned().unwrap_or_default();
                let value = entry.get(1).cloned().unwrap_or_default();
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(16.))
                    .child(div().text_sm().text_color(pal().label_caption).child(label))
                    .child(div().text_sm().text_color(pal().label_primary).child(value))
            })),
    );

    div()
        .flex()
        .flex_col()
        .gap(px(14.))
        .child(settings)
        .child(runtime)
}

// ----------------------------------------------------------- Orquestrador

/// Rótulos das decisões do orquestrador.
fn reason_label(reason: Option<&str>) -> String {
    match reason {
        Some("balanced") => "Equilibrado".to_string(),
        Some("fastest") => "Mais rápido".to_string(),
        Some("reliable") => "Acertividade".to_string(),
        Some("benchmark") => "Sonda de bench".to_string(),
        Some("recovery") => "Recuperação".to_string(),
        Some("failover") => "Failover".to_string(),
        Some("fallback_open") => "Reserva (circuito)".to_string(),
        Some(other) => other.to_string(),
        None => "—".to_string(),
    }
}

/// Rótulos das falhas observadas no proxy.
fn failure_label(kind: Option<&str>) -> String {
    match kind {
        Some("captcha") => "Captcha".to_string(),
        Some("rate_limit") => "Rate limit".to_string(),
        Some("consent") => "Aviso pendente".to_string(),
        Some("auth") => "Autenticação".to_string(),
        Some("client") => "Requisição inválida".to_string(),
        Some("browser") => "Navegador".to_string(),
        Some("stall") => "Timeout / Stall".to_string(),
        Some("server") => "Erro upstream".to_string(),
        Some(other) => other.to_string(),
        None => "Falha".to_string(),
    }
}

/// Rótulos da origem da requisição.
fn source_label(source: Option<&str>) -> String {
    match source {
        Some("orchestrator") => "Orquestrador".to_string(),
        Some("benchmark") => "Benchmark".to_string(),
        Some("direct") => "Direta".to_string(),
        Some(other) => other.to_string(),
        None => "—".to_string(),
    }
}

/// Rótulos do modo de página usado nas medições.
fn page_mode_label(mode: &str) -> String {
    match mode {
        "recycled" => "Reciclada".to_string(),
        "warm" => "Quente".to_string(),
        "cold" => "Fria".to_string(),
        "api" => "API HTTP".to_string(),
        other => other.to_string(),
    }
}

/// Hora do carimbo ISO, sem converter para o fuso local.
fn utc_time(iso: &str) -> String {
    iso.split_once('T')
        .and_then(|(_, rest)| rest.split_once('.').map(|(time, _)| time))
        .unwrap_or(iso)
        .to_string()
}

fn decimal(value: f64) -> String {
    format!("{:.1}", value).replace('.', ",")
}

fn optional_percent(value: Option<f64>) -> String {
    value.map(percent).unwrap_or_else(|| "—".to_string())
}

fn optional_ms(value: Option<f64>) -> String {
    value
        .map(|ms| duration_ms(ms.round() as i64))
        .unwrap_or_else(|| "—".to_string())
}

fn optional_tps(value: Option<f64>) -> String {
    value
        .map(|tps| format!("{} tok/s", decimal(tps)))
        .unwrap_or_else(|| "—".to_string())
}

/// Intensidade semântica de um score (0 a 100) adaptada ao tema ativo.
fn score_heat(score: f64) -> gpui::Rgba {
    let p = pal();
    let value = score.clamp(0.0, 100.0);
    if value >= 85.0 {
        p.state_success
    } else if value >= 70.0 {
        p.state_business_primary
    } else if value >= 50.0 {
        p.label_secondary
    } else {
        p.label_caption
    }
}

/// Linha rótulo/valor usada nos painéis de configuração.
fn config_row(label: impl Into<SharedString>, value: impl Into<SharedString>) -> Div {
    div()
        .flex()
        .items_center()
        .justify_between()
        .gap(px(16.))
        .px(px(10.))
        .py(px(8.))
        .rounded(px(radius::SM))
        .bg(pal().bg_layer_2)
        .child(
            div()
                .text_sm()
                .text_color(pal().label_caption)
                .child(label.into()),
        )
        .child(
            div()
                .text_sm()
                .font_weight(gpui::FontWeight::MEDIUM)
                .text_color(pal().label_primary)
                .child(value.into()),
        )
}

fn task_kind_badge(kind: Option<&str>) -> Div {
    match kind.map(str::trim) {
        Some("planning") => badge("planning", Tone::Api),
        Some("coding") => badge("coding", Tone::Ready),
        Some("extreme") => badge("extreme", Tone::Busy),
        Some(other) if !other.is_empty() => badge(other.to_string(), Tone::Muted),
        _ => badge("—", Tone::Muted),
    }
}

fn waiter_tier_card(title: &str, hint: &str, models: &[String]) -> Div {
    let p = pal();
    div()
        .flex_1()
        .min_w(px(200.))
        .flex()
        .flex_col()
        .gap(px(6.))
        .p(px(12.))
        .rounded(px(radius::MD))
        .bg(p.bg_layer_2)
        .border_1()
        .border_color(p.border_l1)
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .child(
                    div()
                        .text_sm()
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_color(p.label_primary)
                        .child(title.to_string()),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(p.label_caption)
                        .child(hint.to_string()),
                ),
        )
        .child(
            div()
                .flex()
                .flex_wrap()
                .gap(px(4.))
                .when(models.is_empty(), |this| {
                    this.child(
                        div()
                            .text_xs()
                            .text_color(p.label_caption)
                            .child("Nenhum modelo configurado"),
                    )
                })
                .children(models.iter().map(|m| {
                    div()
                        .px(px(7.))
                        .py(px(2.))
                        .rounded(px(5.))
                        .bg(p.bg_layer_1)
                        .border_1()
                        .border_color(p.border_l2)
                        .font_family("monospace")
                        .text_xs()
                        .text_color(p.label_secondary)
                        .child(m.rsplit('/').next().unwrap_or(m).to_string())
                })),
        )
}

fn orchestrator(app: &Playground, cx: &mut Context<Playground>) -> Div {
    let Some(data) = &app.orchestrator else {
        return empty(match &app.orchestrator_error {
            Some(error) => format!("Não foi possível consultar o orquestrador: {}", error),
            None => "Consultando o orquestrador…".to_string(),
        });
    };
    let summary = &data.summary;
    let waiter_on = data.config.waiter_enabled;
    let p = pal();

    let waiter_panel = panel(
        "Waiter Inteligente",
        Some("Roteamento automático por complexidade da tarefa e escalonamento em falhas.".into()),
        div()
            .flex()
            .flex_col()
            .gap(px(12.))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .justify_between()
                    .gap(px(12.))
                    .px(px(12.))
                    .py(px(10.))
                    .rounded(px(radius::MD))
                    .bg(p.bg_layer_2)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(10.))
                            .child(badge(
                                if waiter_on { "Ativo" } else { "Desativado" },
                                if waiter_on { Tone::Ready } else { Tone::Muted },
                            ))
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(p.label_secondary)
                                    .child(format!(
                                        "Contexto extremo: {} chars · Auto-escalar: {}",
                                        number(data.config.extreme_context_chars),
                                        if data.config.auto_escalate_on_error {
                                            "Sim"
                                        } else {
                                            "Não"
                                        }
                                    )),
                            ),
                    )
                    .child(button_small(
                        if waiter_on {
                            "Desativar Waiter"
                        } else {
                            "Ativar Waiter"
                        },
                        !waiter_on,
                        cx.listener(move |app, _event, _window, cx| {
                            app.set_waiter_enabled(!waiter_on, cx);
                        }),
                    )),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap(px(10.))
                    .child(waiter_tier_card(
                        "Planning",
                        "GLM / MiniMax",
                        &data.config.waiter_routing.planning,
                    ))
                    .child(waiter_tier_card(
                        "Coding",
                        "Inkling",
                        &data.config.waiter_routing.coding,
                    ))
                    .child(waiter_tier_card(
                        "Extreme",
                        "Kimi",
                        &data.config.waiter_routing.extreme,
                    )),
            ),
    );

    let cards = metrics_row(vec![
        metric(
            "Líder",
            summary
                .leader
                .clone()
                .unwrap_or_else(|| "Nenhum".to_string()),
        ),
        metric(
            "Acerto efetivo",
            optional_percent(summary.effective_accuracy_pct),
        ),
        metric("Failovers evitados", number(summary.failover_saves)),
        metric("TTFT médio", optional_ms(summary.avg_ttft_ms)),
        metric(
            "Falhas (timeout / erro)",
            format!(
                "{} / {}",
                number(summary.total_timeouts),
                number(summary.total_failures)
            ),
        ),
        metric(
            "Requisições",
            format!(
                "{} · {} resolvidas",
                number(summary.total_requests),
                number(summary.resolved_requests)
            ),
        ),
    ]);

    let config = panel(
        "Roteamento",
        Some(format!("Estratégia: {}", data.config.strategy).into()),
        div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(config_row(
                "Modelos no pool",
                if data.config.models.is_empty() {
                    "—".to_string()
                } else {
                    data.config.models.join(", ")
                },
            ))
            .child(config_row(
                "Timeout de resposta",
                duration_ms(data.config.response_timeout_ms),
            ))
            .child(config_row(
                "Timeout de stall",
                duration_ms(data.config.stall_timeout_ms),
            ))
            .child(config_row(
                "Failovers máximos",
                number(data.config.max_failovers),
            ))
            .child(config_row(
                "Exploração a cada",
                format!("{} requisições", number(data.config.explore_every)),
            ))
            .child(config_row(
                "Benchmark desatualizado após",
                duration_ms(data.config.bench_stale_ms),
            ))
            .child(config_row(
                "Circuito abre após",
                format!("{} falhas", number(data.config.circuit_breaker_failures)),
            ))
            .child(config_row(
                "Recuperação do circuito",
                duration_ms(data.config.circuit_breaker_cooldown_ms),
            )),
    );

    let model_rows = data.models.iter().map(|model| {
        let (status_label, status_tone) = if !model.enabled {
            ("Desativado".to_string(), Tone::Muted)
        } else if !model.available {
            ("Indisponível".to_string(), Tone::Error)
        } else if model.leader {
            ("Líder #1".to_string(), Tone::Ready)
        } else if model.needs_bench {
            (
                if model.bench_reason.as_deref() == Some("cold") {
                    "Sem amostra".to_string()
                } else {
                    "Precisa bench".to_string()
                },
                Tone::Waiting,
            )
        } else {
            ("Saudável".to_string(), Tone::Ready)
        };

        let (circuit_label, circuit_tone) = match model.circuit.as_str() {
            "open" => (
                format!(
                    "Aberto · {} s",
                    (model.cooldown_remaining_ms as f64 / 1000.0).ceil() as i64
                ),
                Tone::Error,
            ),
            "half-open" => ("Meio-aberto".to_string(), Tone::Waiting),
            "closed" => ("Fechado".to_string(), Tone::Ready),
            other => (other.to_string(), Tone::Muted),
        };

        table_row(vec![
            cell(model.model.clone()),
            badge(status_label, status_tone),
            badge(circuit_label, circuit_tone),
            cell(decimal(model.score)).text_color(score_heat(model.score)),
            cell(optional_percent(model.success_rate)),
            cell(format!(
                "{} / {} / {}",
                optional_ms(model.ttft_ewma_ms),
                optional_ms(model.ttft_p50_ms),
                optional_ms(model.ttft_p95_ms)
            )),
            cell(optional_tps(model.tokens_per_sec_ewma)),
            cell(format!(
                "{} ({} ok)",
                number(model.samples),
                number(model.successes)
            )),
        ])
    });

    let models = panel(
        "Modelos do orquestrador",
        Some(
            format!(
                "{} ativos · {} disponíveis",
                summary.enabled_count, summary.available_count
            )
            .into(),
        ),
        div()
            .flex()
            .flex_col()
            .child(table_header(vec![
                "Modelo",
                "Estado",
                "Circuito",
                "Score",
                "Acerto",
                "TTFT (média / p50 / p95)",
                "Velocidade",
                "Amostras",
            ]))
            .children(model_rows),
    );

    let recent_rows = data.recent.iter().take(15).map(|entry| {
        let decision = match &entry.failover_from {
            Some(from) => format!("Failover de {}", from),
            None => reason_label(entry.decision_reason.as_deref()),
        };
        table_row(vec![
            cell(utc_time(&entry.at)),
            task_kind_badge(entry.task_kind.as_deref()),
            cell(source_label(entry.source.as_deref())),
            cell(entry.model.clone()),
            cell(decision),
            badge(
                if entry.ok {
                    "OK".to_string()
                } else if entry.timed_out {
                    "Timeout".to_string()
                } else {
                    failure_label(entry.failure_kind.as_deref())
                },
                if entry.ok { Tone::Ready } else { Tone::Error },
            ),
            cell(optional_ms(entry.ttft_ms)),
            cell(optional_ms(entry.duration_ms)),
            cell(optional_tps(entry.tokens_per_sec)),
        ])
    });

    let recent = panel(
        "Decisões recentes",
        Some("Últimas requisições roteadas pelo backend.".into()),
        div()
            .flex()
            .flex_col()
            .child(table_header(vec![
                "Hora (UTC)",
                "Tarefa",
                "Origem",
                "Modelo",
                "Decisão",
                "Resultado",
                "TTFT",
                "Duração",
                "Velocidade",
            ]))
            .children(recent_rows),
    );

    div()
        .flex()
        .flex_col()
        .gap(px(SECTION_GAP))
        .child(waiter_panel)
        .child(cards)
        .child(config)
        .child(models)
        .child(recent)
}

// -------------------------------------------------------------- Benchmarks

fn benchmarks(app: &Playground) -> Div {
    let Some(data) = &app.benchmarks else {
        return empty(match &app.benchmarks_error {
            Some(error) => format!("Não foi possível consultar os benchmarks: {}", error),
            None => "Consultando benchmarks…".to_string(),
        });
    };
    let summary = &data.summary;

    let cards = metrics_row(vec![
        metric("Amostras", number(summary.samples)),
        metric(
            "Sucesso",
            if summary.samples > 0 {
                format!(
                    "{} ({}/{})",
                    optional_percent(summary.success_rate),
                    number(summary.ok_count),
                    number(summary.samples)
                )
            } else {
                "—".to_string()
            },
        ),
        metric(
            "Duração p50 / p95",
            format!(
                "{} / {}",
                optional_ms(summary.p50_total_ms),
                optional_ms(summary.p95_total_ms)
            ),
        ),
        metric("TTFT médio", optional_ms(summary.avg_ttft_ms)),
        metric(
            "Tokens por segundo",
            optional_tps(summary.avg_tokens_per_sec),
        ),
    ]);

    let stages = panel(
        "Tempos por fase",
        Some(
            format!(
                "{} amostras · {} erros",
                number(summary.samples),
                number(summary.error_count)
            )
            .into(),
        ),
        div()
            .flex()
            .flex_col()
            .child(table_header(vec![
                "Fase",
                "Amostras",
                "Média",
                "p50",
                "p95",
                "Mín / Máx",
            ]))
            .children(data.stages.iter().map(|stage| {
                table_row(vec![
                    cell(stage.label.clone()),
                    cell(number(stage.count)),
                    cell(optional_ms(stage.avg_ms)),
                    cell(optional_ms(stage.p50_ms)),
                    cell(optional_ms(stage.p95_ms)),
                    cell(format!(
                        "{} / {}",
                        optional_ms(stage.min_ms),
                        optional_ms(stage.max_ms)
                    )),
                ])
            })),
    );

    let modes = panel(
        "Por modo de página",
        Some("Fria, quente, reciclada e API HTTP.".into()),
        div()
            .flex()
            .flex_col()
            .child(table_header(vec![
                "Modo",
                "Amostras",
                "Preparo",
                "Submit",
                "Dispatch",
                "Upstream",
                "Stream",
                "p50 / p95",
            ]))
            .children(data.by_page_mode.iter().map(|mode| {
                table_row(vec![
                    badge(page_mode_label(&mode.key), Tone::Api),
                    cell(format!(
                        "{} ({})",
                        number(mode.samples),
                        optional_percent(mode.success_rate)
                    )),
                    cell(optional_ms(mode.avg_page_prep_ms)),
                    cell(optional_ms(mode.avg_submit_ms)),
                    cell(optional_ms(mode.avg_dispatch_ms)),
                    cell(optional_ms(mode.avg_upstream_wait_ms)),
                    cell(optional_ms(mode.avg_stream_ms)),
                    cell(format!(
                        "{} / {}",
                        optional_ms(mode.p50_total_ms),
                        optional_ms(mode.p95_total_ms)
                    )),
                ])
            })),
    );

    let by_model = panel(
        "Por modelo",
        Some("Amostras agregadas por modelo.".into()),
        div()
            .flex()
            .flex_col()
            .child(table_header(vec![
                "Modelo",
                "Amostras",
                "Sucesso",
                "Fila",
                "Duração média",
                "p50 / p95",
                "Tokens/s",
            ]))
            .children(data.by_model.iter().map(|group| {
                table_row(vec![
                    cell(group.key.clone()),
                    cell(number(group.samples)),
                    cell(optional_percent(group.success_rate)),
                    cell(optional_ms(group.avg_queue_ms)),
                    cell(optional_ms(group.avg_total_ms)),
                    cell(format!(
                        "{} / {}",
                        optional_ms(group.p50_total_ms),
                        optional_ms(group.p95_total_ms)
                    )),
                    cell(optional_tps(group.avg_tokens_per_sec)),
                ])
            })),
    );

    let by_transport = panel(
        "Por transporte",
        Some("Playground e API NVIDIA.".into()),
        div()
            .flex()
            .flex_col()
            .child(table_header(vec![
                "Transporte",
                "Amostras",
                "Sucesso",
                "p50 / p95",
                "Tokens/s",
            ]))
            .children(data.by_transport.iter().map(|group| {
                table_row(vec![
                    cell(group.key.clone()),
                    cell(number(group.samples)),
                    cell(optional_percent(group.success_rate)),
                    cell(format!(
                        "{} / {}",
                        optional_ms(group.p50_total_ms),
                        optional_ms(group.p95_total_ms)
                    )),
                    cell(optional_tps(group.avg_tokens_per_sec)),
                ])
            })),
    );

    div()
        .flex()
        .flex_col()
        .gap(px(14.))
        .child(cards)
        .child(stages)
        .child(modes)
        .child(by_model)
        .child(by_transport)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn civil_date_and_weekday_handle_epoch_and_modern_dates() {
        assert_eq!(civil_from_days(0), (1970, 1, 1));
        assert_eq!(weekday_mon0(0), 3); // 1970-01-01 was Thursday (Mon=0)
        // 2026-12-07 is a Monday
        let mut day_idx = 0;
        while civil_from_days(day_idx) != (2026, 12, 7) {
            day_idx += 1;
        }
        assert_eq!(weekday_mon0(day_idx), 0);
        assert_eq!(format_ymd(day_idx), "2026-12-07");
    }

    #[test]
    fn usage_heatmap_builds_53_by_7_grid_and_aggregates_usage() {
        let mut today = 0;
        while civil_from_days(today) != (2026, 12, 7) {
            today += 1;
        }
        let entries = vec![
            UsageEntry {
                day: "2026-12-07".to_string(),
                model: "m1".to_string(),
                account: None,
                calls: 4,
                tokens: 1200,
                measured: 4,
                longest: 500,
            },
            UsageEntry {
                day: "2026-12-07".to_string(),
                model: "m2".to_string(),
                account: None,
                calls: 6,
                tokens: 800,
                measured: 6,
                longest: 700,
            },
        ];
        let (cols, months) = build_usage_heatmap_grid(&entries, today);
        assert_eq!(cols.len(), 53);
        assert!(cols.iter().all(|w| w.len() == 7));
        assert!(!months.is_empty());
        // Last column Monday is 2026-12-07 (visible), Tue..Sun are future
        assert_eq!(cols[52][0], ("2026-12-07".to_string(), 10, 2000, false));
        assert!(cols[52][1].3);
        assert_eq!(heatmap_level(0, 10), 0);
        assert_eq!(heatmap_level(10, 10), 4);
    }
}
