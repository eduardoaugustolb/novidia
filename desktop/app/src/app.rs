use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use gpui::prelude::*;
use gpui::{Context, FocusHandle, KeyDownEvent, SharedString, Timer, Window, div, px};

use crate::api::{
    AccountAction, Approval, Benchmarks, Client, Deliverable, HarnessTool, LogEntry, McpServer,
    ModelInfo, Orchestrator, PlannerState, QuestionSet, Resources, Schedule, Skill, State,
    Telemetry, discover_origin,
};
use crate::host::{HostApproval, HostClient, HostEvent, HostMessage, HostSession, discover_host};
use crate::terminal::{TerminalCommand, TerminalHandle};
use crate::theme::{color, solid};
use crate::ui::layout::{LayoutState, RightbarMode};
use crate::ui::views;
use crate::ui::widgets::button;

/// Coluna arrastada em um gesto de resize.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum DragKind {
    Sidebar,
    Rightbar,
}

/// Estado do gesto de resize em andamento.
#[derive(Clone, Copy, Debug)]
pub struct DragState {
    /// Coluna arrastada.
    pub kind: DragKind,
    /// Última posição horizontal conhecida do ponteiro.
    pub last_x: gpui::Pixels,
}

/// Abas do dock do painel direito, na ordem do registro do harness.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum RightbarTab {
    Files,
    Terminal,
    Plan,
    Approvals,
    Deliverables,
}

impl RightbarTab {
    pub const ALL: [RightbarTab; 5] = [
        RightbarTab::Files,
        RightbarTab::Terminal,
        RightbarTab::Plan,
        RightbarTab::Approvals,
        RightbarTab::Deliverables,
    ];

    pub fn label(self) -> &'static str {
        match self {
            RightbarTab::Files => "Arquivos",
            RightbarTab::Terminal => "Terminal",
            RightbarTab::Plan => "Plano",
            RightbarTab::Approvals => "Aprovações",
            RightbarTab::Deliverables => "Entregáveis",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Section {
    /// Conversa da sessão ativa (slot `main` reservado, sem linha na sidebar).
    Conversation,
    /// Navegador de sessões do workspace (região `sidebar.workspaces`).
    Sessions,
    /// Terminal local (aba do painel direito).
    Terminal,
    Overview,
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
    Plan,
    Approvals,
    Schedule,
    Deliverables,
}

impl Section {
    /// Painéis globais listados na sidebar, na ordem do slot `main`.
    pub const ALL: [Section; 14] = [
        Section::Overview,
        Section::Telemetry,
        Section::Resources,
        Section::Tools,
        Section::Profiles,
        Section::Models,
        Section::Logs,
        Section::Config,
        Section::Orchestrator,
        Section::Benchmarks,
        Section::Harness,
        Section::Plan,
        Section::Approvals,
        Section::Schedule,
    ];

    /// Painéis globais que substituem a conversa no centro.
    pub fn is_global(self) -> bool {
        self != Section::Conversation
    }

    pub fn label(self) -> &'static str {
        match self {
            Section::Conversation => "Conversa",
            Section::Sessions => "Sessões",
            Section::Terminal => "Terminal",
            Section::Overview => "Atividade",
            Section::Telemetry => "Telemetria",
            Section::Resources => "Recursos",
            Section::Tools => "Ferramentas",
            Section::Profiles => "Perfis",
            Section::Models => "Modelos",
            Section::Logs => "Logs",
            Section::Config => "Configurações",
            Section::Orchestrator => "Orquestrador",
            Section::Benchmarks => "Benchmarks",
            Section::Harness => "Harness",
            Section::Plan => "Plano",
            Section::Approvals => "Aprovações",
            Section::Schedule => "Agenda",
            Section::Deliverables => "Entregáveis",
        }
    }

    pub fn note(self) -> &'static str {
        match self {
            Section::Conversation => "Conversa da sessão ativa com o agente.",
            Section::Sessions => "Sessões do harness local, em execução.",
            Section::Terminal => "Shell local com PTY, integrado ao workspace.",
            Section::Overview => "Uso, conexões e rodízio do proxy NVIDIA.",
            Section::Telemetry => "Tokens, categorias e tempos de execução por modelo.",
            Section::Resources => "Uso detalhado de CPU e RAM do proxy e da máquina.",
            Section::Tools => "Índices de uso de tools, MCPs e skills.",
            Section::Profiles => "Perfis locais, sessões e validação.",
            Section::Models => "Catálogo, janela de contexto e uso por modelo.",
            Section::Logs => "Operações recentes do proxy.",
            Section::Config => "Navegador em uso, prioridade, fila e limites de geração.",
            Section::Orchestrator => {
                "Roteamento automático por acertividade, velocidade e failover."
            }
            Section::Benchmarks => "Tempos por fase: fila, preparo, submit, upstream e streaming.",
            Section::Harness => "Skills, servidores MCP e catálogo de tools do harness.",
            Section::Plan => "Objetivos, plano e tarefas do planner do harness.",
            Section::Approvals => "Tools aguardando aprovação e perguntas do agente.",
            Section::Schedule => "Tarefas agendadas pelo harness e suas próximas execuções.",
            Section::Deliverables => "Arquivos entregues ao usuário pelo harness.",
        }
    }
}

/// Resposta em edição de uma pergunta do agente.
#[derive(Debug, Clone, Default)]
pub struct DraftAnswer {
    /// Rótulos selecionados entre as opções oferecidas.
    pub selected: Vec<String>,
    /// Texto livre digitado pelo usuário.
    pub custom: String,
}

/// Rascunho de respostas de um conjunto de perguntas.
#[derive(Debug, Clone, Default)]
pub struct QuestionDraft {
    pub answers: HashMap<String, DraftAnswer>,
}

/// Entidade principal do app: guarda o estado do proxy e orquestra o polling.
pub struct Playground {
    pub client: Client,
    pub origin: String,
    pub section: Section,
    pub state: Option<State>,
    pub telemetry: Option<Telemetry>,
    pub resources: Option<Resources>,
    pub logs: Vec<LogEntry>,
    pub models: Vec<ModelInfo>,
    /// Snapshot do orquestrador (roteamento, circuitos e benchmark).
    pub orchestrator: Option<Orchestrator>,
    /// Último erro ao consultar o orquestrador.
    pub orchestrator_error: Option<String>,
    /// Snapshot das medições por fase do benchmark.
    pub benchmarks: Option<Benchmarks>,
    /// Último erro ao consultar os benchmarks.
    pub benchmarks_error: Option<String>,
    /// Skills publicadas pelo host (`None` enquanto a primeira consulta não volta).
    pub harness_skills: Option<Vec<Skill>>,
    /// Último erro ao consultar as skills.
    pub harness_skills_error: Option<String>,
    /// Servidores MCP publicados pelo host.
    pub harness_servers: Option<Vec<McpServer>>,
    /// Último erro ao consultar os servidores MCP.
    pub harness_servers_error: Option<String>,
    /// Catálogo de tools publicado pelo host.
    pub harness_tools: Option<Vec<HarnessTool>>,
    /// Último erro ao consultar o catálogo de tools.
    pub harness_tools_error: Option<String>,
    /// Itens da seção Harness expandidos (prévia de detalhes).
    pub harness_expanded: HashSet<String>,
    /// Último snapshot válido do planner.
    pub plan_state: Option<PlannerState>,
    /// Último erro ao consultar o planner.
    pub plan_error: Option<String>,
    /// Itens da seção Plano expandidos (prévia de detalhes).
    pub plan_expanded: HashSet<String>,
    /// Último retrato válido das aprovações de tools.
    pub approvals: Option<Vec<Approval>>,
    /// Último erro ao consultar as aprovações.
    pub approvals_error: Option<String>,
    /// Último retrato válido das perguntas do agente.
    pub questions: Option<Vec<QuestionSet>>,
    /// Último erro ao consultar as perguntas.
    pub questions_error: Option<String>,
    /// Rascunhos de resposta por conjunto de perguntas.
    pub question_drafts: HashMap<String, QuestionDraft>,
    /// Handles de foco dos campos de texto livre.
    pub question_focuses: HashMap<String, FocusHandle>,
    /// Último retrato válido da agenda.
    pub schedules: Option<Vec<Schedule>>,
    /// Último erro ao consultar a agenda.
    pub schedules_error: Option<String>,
    /// Itens da seção Agenda expandidos (prévia de detalhes).
    pub schedule_expanded: HashSet<String>,
    /// Último retrato válido dos entregáveis.
    pub deliverables: Option<Vec<Deliverable>>,
    /// Último erro ao consultar os entregáveis.
    pub deliverables_error: Option<String>,
    pub online: bool,
    pub message: Option<String>,
    pub busy: bool,
    pub scope: Option<String>,
    pub host: HostClient,
    pub host_online: bool,
    pub sessions: Vec<HostSession>,
    pub messages: Vec<HostMessage>,
    pub active_session: Option<String>,
    /// Aprovação de tool pendente na sessão ativa.
    pub pending_approval: Option<HostApproval>,
    /// Texto recebido ao vivo pelo stream SSE da sessão ativa.
    pub live_text: String,
    /// Sessão cujo stream SSE está aberto.
    pub stream_session: Option<String>,
    /// Fila de eventos recebidos pela thread do stream SSE.
    pub events: Arc<Mutex<Vec<HostEvent>>>,
    /// Terminal local em execução.
    pub terminal: Option<TerminalHandle>,
    /// Linhas atuais do terminal.
    pub terminal_lines: Vec<String>,
    /// Texto em edição no terminal.
    pub terminal_draft: String,
    /// Handle de foco do campo do terminal.
    pub terminal_focus: FocusHandle,
    /// Texto em edição no compositor de conversa.
    pub draft: String,
    /// Handle de foco do compositor (gpUI 0.2.2 não tem input de texto pronto).
    pub focus: FocusHandle,
    pub sending: bool,
    /// Modelo escolhido pelo usuário para as novas mensagens.
    pub selected_model: Option<String>,
    /// Estado de layout do frame (larguras, colapso, painel direito).
    pub layout: LayoutState,
    /// Aba ativa do dock do painel direito.
    pub rightbar_tab: RightbarTab,
    /// Texto da busca de sessões na sidebar.
    pub sidebar_search: String,
    /// Gesto de resize em andamento, se houver.
    pub drag: Option<DragState>,
    /// Handle de foco da busca de sessões.
    pub sidebar_search_focus: FocusHandle,
}

impl Playground {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let origin = discover_origin();
        let mut playground = Self {
            client: Client::new(origin.clone()),
            origin,
            section: Section::Overview,
            state: None,
            telemetry: None,
            resources: None,
            logs: Vec::new(),
            models: Vec::new(),
            orchestrator: None,
            orchestrator_error: None,
            benchmarks: None,
            benchmarks_error: None,
            harness_skills: None,
            harness_skills_error: None,
            harness_servers: None,
            harness_servers_error: None,
            harness_tools: None,
            harness_tools_error: None,
            harness_expanded: HashSet::new(),
            plan_state: None,
            plan_error: None,
            plan_expanded: HashSet::new(),
            approvals: None,
            approvals_error: None,
            questions: None,
            questions_error: None,
            question_drafts: HashMap::new(),
            question_focuses: HashMap::new(),
            schedules: None,
            schedules_error: None,
            schedule_expanded: HashSet::new(),
            deliverables: None,
            deliverables_error: None,
            online: false,
            message: None,
            busy: false,
            scope: None,
            host: HostClient::new(discover_host()),
            host_online: false,
            sessions: Vec::new(),
            messages: Vec::new(),
            active_session: None,
            pending_approval: None,
            live_text: String::new(),
            stream_session: None,
            events: Arc::new(Mutex::new(Vec::new())),
            terminal: None,
            terminal_lines: Vec::new(),
            terminal_draft: String::new(),
            terminal_focus: cx.focus_handle(),
            draft: String::new(),
            focus: cx.focus_handle(),
            sending: false,
            selected_model: None,
            layout: LayoutState::default(),
            drag: None,
            rightbar_tab: RightbarTab::Files,
            sidebar_search: String::new(),
            sidebar_search_focus: cx.focus_handle(),
        };
        playground.start_polling(cx);
        playground
    }

    fn start_polling(&mut self, cx: &mut Context<Self>) {
        let origin = self.origin.clone();
        cx.spawn(async move |this, cx| {
            loop {
                let state = {
                    let origin = origin.clone();
                    cx.background_executor()
                        .spawn(async move { Client::new(origin).state() })
                }
                .await;
                let telemetry = {
                    let origin = origin.clone();
                    cx.background_executor()
                        .spawn(async move { Client::new(origin).telemetry() })
                }
                .await;
                let logs = {
                    let origin = origin.clone();
                    cx.background_executor()
                        .spawn(async move { Client::new(origin).logs() })
                }
                .await;
                let models = {
                    let origin = origin.clone();
                    cx.background_executor()
                        .spawn(async move { Client::new(origin).models() })
                }
                .await;
                let orchestrator = {
                    let origin = origin.clone();
                    cx.background_executor()
                        .spawn(async move { Client::new(origin).orchestrator() })
                }
                .await;
                let benchmarks = {
                    let origin = origin.clone();
                    cx.background_executor()
                        .spawn(async move { Client::new(origin).benchmarks() })
                }
                .await;
                let wants_resources = this
                    .read_with(cx, |app: &Playground, _| app.section == Section::Resources)
                    .unwrap_or(false);
                let wants_harness = this
                    .read_with(cx, |app: &Playground, _| app.section == Section::Harness)
                    .unwrap_or(false);
                let wants_plan = this
                    .read_with(cx, |app: &Playground, _| app.section == Section::Plan)
                    .unwrap_or(false);
                let wants_sessions = this
                    .read_with(cx, |app: &Playground, _| app.section == Section::Sessions)
                    .unwrap_or(false);
                let wants_approvals = this
                    .read_with(cx, |app: &Playground, _| app.section == Section::Approvals)
                    .unwrap_or(false);
                let wants_schedules = this
                    .read_with(cx, |app: &Playground, _| app.section == Section::Schedule)
                    .unwrap_or(false);
                let wants_deliverables = this
                    .read_with(cx, |app: &Playground, _| {
                        app.section == Section::Deliverables
                    })
                    .unwrap_or(false);
                let host = if wants_sessions {
                    let client = HostClient::new(discover_host());
                    let sessions = cx
                        .background_executor()
                        .spawn(async move { client.sessions() })
                        .await;
                    let active = this
                        .read_with(cx, |app: &Playground, _| app.active_session.clone())
                        .unwrap_or(None);
                    let conversation = match active {
                        Some(active) => {
                            let client = HostClient::new(discover_host());
                            let session = active.clone();
                            let (messages, approval) = cx
                                .background_executor()
                                .spawn(async move {
                                    let messages = client.messages(&session).ok();
                                    let approval = client.pending_approval(&session).ok().flatten();
                                    (messages, approval)
                                })
                                .await;
                            Some((messages, approval))
                        }
                        None => None,
                    };
                    Some((sessions, conversation))
                } else {
                    None
                };
                let resources = if wants_resources {
                    let client = Client::new(origin.clone());
                    Some(
                        cx.background_executor()
                            .spawn(async move { client.resources() })
                            .await,
                    )
                } else {
                    None
                };
                let plan = if wants_plan {
                    let client = Client::harness();
                    Some(
                        cx.background_executor()
                            .spawn(async move { client.planner_state() })
                            .await,
                    )
                } else {
                    None
                };
                let harness = if wants_harness {
                    let client = Client::harness();
                    let skills_client = client.clone();
                    let servers_client = client.clone();
                    let tools_client = client;
                    let skills = cx
                        .background_executor()
                        .spawn(async move { skills_client.skills() });
                    let servers = cx
                        .background_executor()
                        .spawn(async move { servers_client.mcp_servers() });
                    let tools = cx
                        .background_executor()
                        .spawn(async move { tools_client.tools() });
                    Some((skills.await, servers.await, tools.await))
                } else {
                    None
                };
                let approvals = if wants_approvals {
                    let client = Client::harness();
                    let approvals_client = client.clone();
                    let questions_client = client;
                    let pending = cx
                        .background_executor()
                        .spawn(async move { approvals_client.approvals() });
                    let asked = cx
                        .background_executor()
                        .spawn(async move { questions_client.questions() });
                    Some((pending.await, asked.await))
                } else {
                    None
                };
                let schedules = if wants_schedules {
                    let client = Client::harness();
                    Some(
                        cx.background_executor()
                            .spawn(async move { client.schedules() })
                            .await,
                    )
                } else {
                    None
                };
                let deliverables = if wants_deliverables {
                    let client = Client::harness();
                    Some(
                        cx.background_executor()
                            .spawn(async move { client.deliverables() })
                            .await,
                    )
                } else {
                    None
                };

                let _ = this.update(cx, |app, cx| {
                    app.online = state.is_ok();
                    if let Ok(state) = state {
                        app.state = Some(state);
                    }
                    if let Ok(telemetry) = telemetry {
                        app.telemetry = Some(telemetry);
                    }
                    if let Ok(logs) = logs {
                        app.logs = logs.logs;
                    }
                    if let Ok(models) = models {
                        app.models = models.data;
                    }
                    match orchestrator {
                        Ok(snapshot) => {
                            app.orchestrator = Some(snapshot);
                            app.orchestrator_error = None;
                        }
                        Err(error) => app.orchestrator_error = Some(error),
                    }
                    match benchmarks {
                        Ok(snapshot) => {
                            app.benchmarks = Some(snapshot);
                            app.benchmarks_error = None;
                        }
                        Err(error) => app.benchmarks_error = Some(error),
                    }
                    if let Some(Ok(resources)) = resources {
                        app.resources = Some(resources);
                    }
                    if let Some(result) = plan {
                        match result {
                            Ok(snapshot) => {
                                app.plan_state = Some(snapshot);
                                app.plan_error = None;
                            }
                            Err(error) => app.plan_error = Some(error),
                        }
                    }
                    if let Some((skills, servers, tools)) = harness {
                        match skills {
                            Ok(catalog) => {
                                app.harness_skills = Some(catalog.skills);
                                app.harness_skills_error = None;
                            }
                            Err(error) => app.harness_skills_error = Some(error),
                        }
                        match servers {
                            Ok(catalog) => {
                                app.harness_servers = Some(catalog.servers);
                                app.harness_servers_error = None;
                            }
                            Err(error) => app.harness_servers_error = Some(error),
                        }
                        match tools {
                            Ok(catalog) => {
                                app.harness_tools = Some(catalog.tools);
                                app.harness_tools_error = None;
                            }
                            Err(error) => app.harness_tools_error = Some(error),
                        }
                    }
                    if let Some((pending, asked)) = approvals {
                        match pending {
                            Ok(catalog) => {
                                app.approvals = Some(catalog.approvals);
                                app.approvals_error = None;
                            }
                            Err(error) => app.approvals_error = Some(error),
                        }
                        match asked {
                            Ok(catalog) => {
                                for set in &catalog.questions {
                                    for question in &set.questions {
                                        let key =
                                            crate::ui::approvals::focus_key(&set.id, &question.id);
                                        app.question_focuses
                                            .entry(key)
                                            .or_insert_with(|| cx.focus_handle());
                                    }
                                }
                                app.questions = Some(catalog.questions);
                                app.questions_error = None;
                            }
                            Err(error) => app.questions_error = Some(error),
                        }
                    }
                    if let Some(result) = schedules {
                        match result {
                            Ok(catalog) => {
                                app.schedules = Some(catalog.schedules);
                                app.schedules_error = None;
                            }
                            Err(error) => app.schedules_error = Some(error),
                        }
                    }
                    if let Some(result) = deliverables {
                        match result {
                            Ok(catalog) => {
                                app.deliverables = Some(catalog.deliverables);
                                app.deliverables_error = None;
                            }
                            Err(error) => app.deliverables_error = Some(error),
                        }
                    }
                    if let Some((sessions, conversation)) = host {
                        app.host_online = sessions.is_ok();
                        if let Ok(sessions) = sessions {
                            app.sessions = sessions;
                        }
                        if let Some((messages, approval)) = conversation {
                            if let Some(messages) = messages {
                                app.messages = messages;
                            }
                            app.pending_approval = approval;
                        }
                    }
                    app.refresh_terminal(cx);
                    cx.notify();
                });

                Timer::after(Duration::from_secs(2)).await;
            }
        })
        .detach();
    }

    /// Executa uma ação remota sem travar a interface.
    pub fn run_action<F>(&mut self, cx: &mut Context<Self>, action: F)
    where
        F: FnOnce(Client) -> Result<String, String> + Send + 'static,
    {
        self.busy = true;
        let client = self.client.clone();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { action(client) })
                .await;
            let _ = this.update(cx, |app, cx| {
                app.busy = false;
                app.message = Some(match result {
                    Ok(message) => message,
                    Err(error) => format!("Falhou: {}", error),
                });
                cx.notify();
            });
        })
        .detach();
    }

    pub fn validate_profile(&mut self, cx: &mut Context<Self>, id: String) {
        self.run_action(cx, move |client| {
            let result = client.account_action(&AccountAction {
                action: "validate".into(),
                id: Some(id.clone()),
                ..Default::default()
            })?;
            let authenticated = result
                .get("authenticated")
                .and_then(|value| value.as_bool())
                .unwrap_or(false);
            Ok(if authenticated {
                format!("Sessão válida para {}.", id)
            } else {
                format!("Entre novamente em {}.", id)
            })
        });
    }

    pub fn sync_keys(&mut self, cx: &mut Context<Self>) {
        self.run_action(cx, |client| {
            let result = client.account_action(&AccountAction {
                action: "sync".into(),
                ..Default::default()
            })?;
            let added = result
                .get("added")
                .and_then(|value| value.as_array())
                .map(|v| v.len())
                .unwrap_or(0);
            let removed = result
                .get("removed")
                .and_then(|value| value.as_array())
                .map(|v| v.len())
                .unwrap_or(0);
            let updated = result
                .get("updated")
                .and_then(|value| value.as_array())
                .map(|v| v.len())
                .unwrap_or(0);
            Ok(format!(
                "Chaves sincronizadas: {} adicionadas, {} rotacionadas, {} removidas.",
                added, updated, removed
            ))
        });
    }

    pub fn restart_proxy(&mut self, cx: &mut Context<Self>) {
        self.run_action(cx, |client| {
            client.restart("all", true)?;
            Ok("Proxy reiniciado sem interromper as gerações ativas.".to_string())
        });
    }

    pub fn reset_peaks(&mut self, cx: &mut Context<Self>) {
        self.run_action(cx, |client| {
            client.reset_peaks()?;
            Ok("Picos de CPU e RAM zerados.".to_string())
        });
    }

    /// Processa uma tecla no compositor de conversa.
    pub fn on_composer_key(
        &mut self,
        event: &KeyDownEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event.keystroke.key.as_str() {
            "enter" | "return" => {
                self.send_draft(cx);
                return;
            }
            "backspace" => {
                self.draft.pop();
                cx.notify();
                return;
            }
            "space" if event.keystroke.modifiers.control => {
                self.draft.clear();
                cx.notify();
                return;
            }
            _ => {}
        }

        if let Some(character) = crate::ui::composer::key_to_char(event) {
            self.draft.push(character);
            cx.notify();
        }
    }

    /// Escolhe o modelo usado pelas próximas mensagens.
    pub fn select_model(&mut self, model: Option<String>, cx: &mut Context<Self>) {
        self.selected_model = model;
        cx.notify();
    }

    /// Expande ou recolhe os detalhes de um item da seção Harness.
    pub fn toggle_harness_item(&mut self, key: String, cx: &mut Context<Self>) {
        if !self.harness_expanded.remove(&key) {
            self.harness_expanded.insert(key);
        }
        cx.notify();
    }

    /// Expande ou recolhe os detalhes de um item da seção Plano.
    pub fn toggle_plan_item(&mut self, key: String, cx: &mut Context<Self>) {
        if !self.plan_expanded.remove(&key) {
            self.plan_expanded.insert(key);
        }
        cx.notify();
    }

    /// Expande ou recolhe os detalhes de um item da seção Agenda.
    pub fn toggle_schedule_item(&mut self, key: String, cx: &mut Context<Self>) {
        if !self.schedule_expanded.remove(&key) {
            self.schedule_expanded.insert(key);
        }
        cx.notify();
    }

    /// Aprova ou recusa uma tool pendente publicada pelo host.
    pub fn resolve_tool_approval(&mut self, id: String, approved: bool, cx: &mut Context<Self>) {
        let client = Client::harness();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { client.approve(&id, approved) })
                .await;
            let _ = this.update(cx, |app, cx| {
                app.message = Some(match result {
                    Ok(_) if approved => "Tool aprovada.".to_string(),
                    Ok(_) => "Tool recusada.".to_string(),
                    Err(error) => format!("Falha na aprovação: {}", error),
                });
                cx.notify();
            });
        })
        .detach();
    }

    /// Seleciona ou desmarca uma opção de uma pergunta do agente.
    pub fn toggle_question_option(
        &mut self,
        set_id: &str,
        question_id: &str,
        option: &str,
        multi_select: bool,
        cx: &mut Context<Self>,
    ) {
        let draft = self.question_drafts.entry(set_id.to_string()).or_default();
        let answer = draft.answers.entry(question_id.to_string()).or_default();
        crate::ui::approvals::toggle_selection(&mut answer.selected, option, multi_select);
        cx.notify();
    }

    /// Atualiza o texto livre de uma pergunta do agente.
    pub fn set_question_custom(
        &mut self,
        set_id: &str,
        question_id: &str,
        custom: String,
        cx: &mut Context<Self>,
    ) {
        let draft = self.question_drafts.entry(set_id.to_string()).or_default();
        let answer = draft.answers.entry(question_id.to_string()).or_default();
        answer.custom = custom;
        cx.notify();
    }

    /// Move o foco para o campo de texto livre de uma pergunta.
    pub fn focus_question_custom(&mut self, set_id: &str, question_id: &str, window: &mut Window) {
        let key = crate::ui::approvals::focus_key(set_id, question_id);
        if let Some(handle) = self.question_focuses.get(&key) {
            handle.focus(window);
        }
    }

    /// Teclas do campo de texto livre de uma pergunta.
    pub fn on_question_key(
        &mut self,
        event: &KeyDownEvent,
        set_id: &str,
        question_id: &str,
        cx: &mut Context<Self>,
    ) {
        match event.keystroke.key.as_str() {
            "enter" | "return" => {
                self.submit_question_answer(set_id, cx);
                return;
            }
            "backspace" => {
                let draft = self.question_drafts.entry(set_id.to_string()).or_default();
                let answer = draft.answers.entry(question_id.to_string()).or_default();
                answer.custom.pop();
                cx.notify();
                return;
            }
            "space" if event.keystroke.modifiers.control => {
                let draft = self.question_drafts.entry(set_id.to_string()).or_default();
                let answer = draft.answers.entry(question_id.to_string()).or_default();
                answer.custom.clear();
                cx.notify();
                return;
            }
            _ => {}
        }

        if let Some(character) = crate::ui::composer::key_to_char(event) {
            let draft = self.question_drafts.entry(set_id.to_string()).or_default();
            let answer = draft.answers.entry(question_id.to_string()).or_default();
            answer.custom.push(character);
            cx.notify();
        }
    }

    /// Envia as respostas do conjunto de perguntas ao agente.
    pub fn submit_question_answer(&mut self, set_id: &str, cx: &mut Context<Self>) {
        let Some(set) = self
            .questions
            .as_ref()
            .and_then(|sets| sets.iter().find(|set| set.id == set_id))
            .cloned()
        else {
            return;
        };
        let draft = self
            .question_drafts
            .get(set_id)
            .cloned()
            .unwrap_or_default();
        let answers = crate::ui::approvals::build_answers(&set, &draft);
        if answers.iter().all(|answer| {
            answer.selected.is_empty()
                && answer
                    .custom
                    .as_deref()
                    .map(str::trim)
                    .unwrap_or_default()
                    .is_empty()
        }) {
            self.message = Some("Selecione uma opção ou escreva uma resposta livre.".to_string());
            cx.notify();
            return;
        }

        let client = Client::harness();
        let set_id = set_id.to_string();
        let request_id = set_id.clone();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { client.answer_question(&request_id, &answers) })
                .await;
            let _ = this.update(cx, |app, cx| {
                app.message = Some(match result {
                    Ok(_) => {
                        app.question_drafts.remove(&set_id);
                        "Resposta enviada ao agente.".to_string()
                    }
                    Err(error) => format!("Falha ao responder: {}", error),
                });
                cx.notify();
            });
        })
        .detach();
    }

    /// Cria uma sessão nova no host local.
    pub fn create_session(&mut self, cx: &mut Context<Self>) {
        let client = self.host.clone();
        let model = self.selected_model.clone();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { client.create_session(Some("Nova sessão"), model.as_deref()) })
                .await;
            let _ = this.update(cx, |app, cx| {
                match result {
                    Ok(session) => {
                        app.active_session = Some(session.id.clone());
                        app.sessions.push(session);
                        app.message = Some("Sessão criada.".to_string());
                    }
                    Err(error) => {
                        app.message = Some(format!("Falha ao criar a sessão: {}", error));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Resolve a aprovação de tool pendente.
    pub fn resolve_approval(&mut self, approved: bool, cx: &mut Context<Self>) {
        let Some(approval) = self.pending_approval.clone() else {
            return;
        };
        let client = self.host.clone();
        let session = self.active_session.clone();
        let tool = approval.tool.clone();
        let id = approval.id.clone();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    client.approve_tool(&tool, session.as_deref(), Some(&id), approved)
                })
                .await;
            let _ = this.update(cx, |app, cx| {
                match result {
                    Ok(()) => {
                        app.pending_approval = None;
                        app.message = Some(if approved {
                            "Tool aprovada.".to_string()
                        } else {
                            "Tool recusada.".to_string()
                        });
                    }
                    Err(error) => {
                        app.message = Some(format!("Falha na aprovação: {}", error));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Seleciona uma sessão e abre o stream SSE dela.
    pub fn select_session(&mut self, id: String, cx: &mut Context<Self>) {
        self.active_session = Some(id.clone());
        self.open_stream(id, cx);
        cx.notify();
    }

    /// Abre (ou troca) o stream SSE da sessão.
    fn open_stream(&mut self, session: String, cx: &mut Context<Self>) {
        if self.stream_session.as_deref() == Some(session.as_str()) {
            return;
        }
        self.stream_session = Some(session.clone());
        self.live_text.clear();

        let buffer = Arc::new(Mutex::new(Vec::new()));
        self.events = buffer.clone();
        let client = self.host.clone();
        let session_for_thread = session.clone();
        std::thread::spawn(move || {
            let _ = client.stream_events(&session_for_thread, |event| {
                if let Ok(mut queue) = buffer.lock() {
                    queue.push(event);
                }
            });
        });

        cx.spawn(async move |this, cx| {
            loop {
                Timer::after(Duration::from_millis(120)).await;
                let drained = this
                    .read_with(cx, |app: &Playground, _| {
                        let mut queue =
                            app.events.lock().unwrap_or_else(|error| error.into_inner());
                        std::mem::take(&mut *queue)
                    })
                    .unwrap_or_default();
                if drained.is_empty() {
                    continue;
                }
                let _ = this.update(cx, |app, cx| {
                    for event in drained {
                        match event.kind.as_str() {
                            "assistant.delta" => {
                                if let Some(text) =
                                    event.data.get("text").and_then(|value| value.as_str())
                                {
                                    app.live_text.push_str(text);
                                }
                            }
                            "agent.done" => {
                                if !app.live_text.is_empty() {
                                    app.live_text.push('\n');
                                }
                            }
                            "agent.error" => {
                                let message = event
                                    .data
                                    .get("message")
                                    .and_then(|value| value.as_str())
                                    .unwrap_or("erro desconhecido");
                                app.message = Some(format!("O agente falhou: {}", message));
                            }
                            _ => {}
                        }
                    }
                    cx.notify();
                });
            }
        })
        .detach();
    }

    /// Inicia o terminal local.
    pub fn start_terminal(&mut self, cx: &mut Context<Self>) {
        if self.terminal.is_some() {
            return;
        }
        match crate::terminal::spawn_shell(None) {
            Ok(handle) => {
                self.terminal = Some(handle);
                self.message = Some("Terminal iniciado.".to_string());
            }
            Err(error) => {
                self.message = Some(format!("Falha ao iniciar o terminal: {}", error));
            }
        }
        cx.notify();
    }

    /// Envia a linha digitada no terminal.
    pub fn send_terminal_line(&mut self, cx: &mut Context<Self>) {
        let text = self.terminal_draft.trim().to_string();
        if text.is_empty() {
            return;
        }
        self.terminal_draft.clear();
        if let Some(terminal) = &self.terminal {
            terminal.send(TerminalCommand::Input(text));
        }
        cx.notify();
    }

    /// Teclas do campo do terminal.
    pub fn on_terminal_key(
        &mut self,
        event: &KeyDownEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event.keystroke.key.as_str() {
            "enter" | "return" => {
                self.send_terminal_line(cx);
                return;
            }
            "backspace" => {
                self.terminal_draft.pop();
                cx.notify();
                return;
            }
            _ => {}
        }
        if let Some(character) = crate::ui::composer::key_to_char(event) {
            self.terminal_draft.push(character);
            cx.notify();
        }
    }

    /// Atualiza as linhas do terminal vindas da thread do processo.
    pub fn refresh_terminal(&mut self, cx: &mut Context<Self>) {
        let Some(terminal) = &self.terminal else {
            return;
        };
        let (lines, status) = terminal.snapshot();
        if lines != self.terminal_lines {
            self.terminal_lines = lines;
            cx.notify();
        }
        if let Some(status) = status {
            if self.message.as_deref() != Some(status.as_str()) {
                self.message = Some(status);
                cx.notify();
            }
        }
    }

    /// Envia o texto do compositor para a sessão ativa.
    pub fn send_draft(&mut self, cx: &mut Context<Self>) {
        let text = self.draft.trim().to_string();
        if text.is_empty() {
            return;
        }
        let Some(session) = self.active_session.clone() else {
            self.message = Some("Selecione uma sessão antes de enviar.".to_string());
            cx.notify();
            return;
        };

        self.draft.clear();
        self.sending = true;
        let client = self.host.clone();
        let send_model = self.selected_model.clone();
        cx.spawn(async move |this, cx| {
            let send_client = client.clone();
            let send_session = session.clone();
            let send_text = text.clone();
            let result = cx
                .background_executor()
                .spawn(async move {
                    send_client.send_message(&send_session, &send_text, send_model.as_deref())
                })
                .await;
            let messages = cx
                .background_executor()
                .spawn(async move { client.messages(&session) })
                .await;
            let _ = this.update(cx, |app, cx| {
                app.sending = false;
                match result {
                    Ok(()) => {
                        if let Ok(messages) = messages {
                            app.messages = messages;
                        }
                    }
                    Err(error) => {
                        app.draft = text.clone();
                        app.message = Some(format!("Falha ao enviar: {}", error));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }
}

impl Render for Playground {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let width = f32::from(window.viewport_size().width);
        if (self.layout.viewport_width - width).abs() > 1.0 {
            self.layout.set_viewport_width(width);
        }

        div()
            .flex()
            .size_full()
            .bg(solid(color::CANVAS))
            .text_color(solid(color::INK))
            .child(crate::ui::shell::frame(self, cx))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn navigation_includes_the_harness_section() {
        assert!(Section::ALL.contains(&Section::Harness));
        assert_eq!(Section::Harness.label(), "Harness");
    }

    #[test]
    fn navigation_includes_the_approvals_and_the_new_sections() {
        assert!(Section::ALL.contains(&Section::Approvals));
        assert_eq!(Section::Approvals.label(), "Aprovações");
        assert!(Section::ALL.contains(&Section::Schedule));
        assert_eq!(Section::Schedule.label(), "Agenda");
        assert!(Section::ALL.contains(&Section::Deliverables));
        assert_eq!(Section::Deliverables.label(), "Entregáveis");
        assert_eq!(Section::ALL.last(), Some(&Section::Deliverables));
        assert_eq!(Section::ALL.len(), 17);
    }

    #[test]
    fn navigation_labels_are_unique() {
        let mut labels: Vec<&str> = Section::ALL.iter().map(|section| section.label()).collect();
        labels.sort_unstable();
        let count = labels.len();
        labels.dedup();
        assert_eq!(labels.len(), count);
    }
}
