use std::cell::RefCell;

use gpui::prelude::*;
use gpui::{Context, Div, SharedString, StatefulInteractiveElement, div, px, uniform_list};

use crate::app::Playground;
use crate::theme::{palette, radius, type_size};
use crate::ui::widgets::{
    Tone, badge, bytes, cell, duration_ms, metric, number, panel, percent, table_header, table_row,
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
                .px(px(20.))
                .pb(px(24.))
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

    div()
        .flex()
        .flex_col()
        .gap(px(8.))
        .px(px(20.))
        .pt(px(16.))
        .border_b_1()
        .border_color(pal().border_l2)
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(10.))
                .child(crate::ui::shell::sidebar_toggle_button(app, cx))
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
                                .child("Proxy"),
                        )
                        .child(
                            div()
                                .truncate()
                                .text_sm()
                                .text_color(pal().label_caption)
                                .child(
                                    "Consolidado do proxy NVIDIA: uso, telemetria e roteamento.",
                                ),
                        ),
                ),
        )
        .child(strip)
}

/// Conteúdo da aba ativa do painel Proxy, reaproveitando as visões antigas.
fn proxy_content(app: &Playground, cx: &mut Context<Playground>) -> Div {
    let content = match active_tab() {
        ProxyTab::Activity => overview(app),
        ProxyTab::Telemetry => telemetry(app),
        ProxyTab::Resources => resources(app, cx),
        ProxyTab::Tools => tools(app),
        ProxyTab::Profiles => profiles(app, cx),
        ProxyTab::Models => models(app),
        ProxyTab::Logs => logs(app),
        ProxyTab::Config => config(app),
        ProxyTab::Orchestrator => orchestrator(app),
        ProxyTab::Benchmarks => benchmarks(app),
        ProxyTab::Harness => crate::ui::harness::render(app, cx),
    };
    div().flex_1().min_h_0().pt(px(20.)).child(content)
}

/// Painel real de Plugins e Extensões do harness (`ui-plugin-manager`):
/// exibe bundles carregados (Skills, Servidores MCP e Ferramentas) em cards
/// agrupados com badges de estado e expansão de detalhes.
pub fn plugins_panel(app: &Playground, cx: &mut Context<Playground>) -> gpui::Stateful<Div> {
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
                        .child("Inicie `novidia serve` para carregar skills, servidores MCP e catálogo de ferramentas."),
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
        .gap(px(16.))
        .size_full()
        .min_h_0()
        .overflow_y_scroll()
        .p(px(20.))
        .child(summary)
        .child(body)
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

fn overview(app: &Playground) -> Div {
    let Some(state) = &app.state else {
        return empty("Conectando ao proxy…");
    };

    let usage: Vec<_> = app
        .state
        .as_ref()
        .map(|state| state.usage.clone())
        .unwrap_or_default();
    let scoped: Vec<_> = match &app.scope {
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
        .map(|entry| entry.day.clone())
        .collect::<std::collections::BTreeSet<_>>()
        .len();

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
        "Rodízio",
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
            .children(state.accounts.iter().take(8).map(|account| {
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
                    .child(badge(state_label, tone))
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
        .gap(px(14.))
        .child(summary)
        .child(pool)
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

fn resources(app: &Playground, _cx: &mut Context<Playground>) -> Div {
    let Some(resources) = &app.resources else {
        return empty("Coletando CPU e memória…");
    };
    let summary = &resources.summary;
    let host = &resources.host;

    let cards = metrics_row(vec![
        metric("RAM do proxy (PSS)", bytes(summary.pss_bytes)),
        metric("CPU do proxy", percent(summary.cpu_pct)),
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

    let components = panel(
        "Componentes",
        Some("Uso por parte do proxy.".into()),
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
        "Processos",
        Some("Detalhamento por processo.".into()),
        div()
            .flex()
            .flex_col()
            .child(table_header(vec!["Processo", "CPU", "PSS (RAM)"]))
            .children(resources.processes.iter().map(|process| {
                table_row(vec![
                    cell(format!("{} · {}", process.role, process.pid)),
                    cell(percent(process.cpu_pct)),
                    cell(bytes(process.pss_bytes)),
                ])
            })),
    );

    div()
        .flex()
        .flex_col()
        .gap(px(14.))
        .child(cards)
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

fn orchestrator(app: &Playground) -> Div {
    let Some(data) = &app.orchestrator else {
        return empty(match &app.orchestrator_error {
            Some(error) => format!("Não foi possível consultar o orquestrador: {}", error),
            None => "Consultando o orquestrador…".to_string(),
        });
    };
    let summary = &data.summary;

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
        Some("Últimas requisições do proxy.".into()),
        div()
            .flex()
            .flex_col()
            .child(table_header(vec![
                "Hora (UTC)",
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
        .gap(px(14.))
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
