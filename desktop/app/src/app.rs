use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use gpui::prelude::*;
use gpui::{Context, FocusHandle, KeyDownEvent, Timer, Window, div};

use crate::api::{
    AccountAction, Approval, Benchmarks, Client, Deliverable, HarnessTool, LogEntry, McpServer,
    ModelInfo, Orchestrator, PlannerState, QuestionSet, Resources, Schedule, Skill, State,
    Telemetry, discover_origin,
};
use crate::backend::{BackendManager, BackendState};
use crate::host::{
    HostApproval, HostClient, HostEvent, HostMessage, HostSession, WorkspaceEntry, WorkspaceFile,
    WorkspaceMatch, discover_endpoint,
};
use crate::terminal::{TerminalCommand, TerminalHandle};
use crate::ui::layout::LayoutState;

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
    /// Posição horizontal do ponteiro no início do arrasto.
    pub start_x: gpui::Pixels,
    /// Largura da coluna no início do arrasto.
    pub start_width: f32,
}

/// Calcula a largura alvo a partir do ponto inicial do arrasto, evitando drift após clamp.
pub fn drag_target_width(drag: DragState, current_x: gpui::Pixels) -> f32 {
    let dx = f32::from(current_x - drag.start_x);
    match drag.kind {
        DragKind::Sidebar => drag.start_width + dx,
        DragKind::Rightbar => drag.start_width - dx,
    }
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
    /// Conversa da sessão ativa (padrão; slot `main` reservado).
    Conversation,
    /// Painel consolidado do proxy NVIDIA (atividade, telemetria, modelos…).
    Proxy,
    /// Tarefas agendadas pelo harness.
    Automation,
    /// Gerenciador de plugins do harness.
    Plugins,
    /// Preferências do app (tema, modelos, proxy).
    Settings,
}

impl Section {
    /// Painéis listados na sidebar, na ordem do slot `main`.
    pub const ALL: [Section; 5] = [
        Section::Conversation,
        Section::Proxy,
        Section::Automation,
        Section::Plugins,
        Section::Settings,
    ];

    /// Painéis globais que substituem a conversa no centro.
    pub fn is_global(self) -> bool {
        self != Section::Conversation
    }

    /// Seção exibida no boot (a conversa, como no dsh).
    pub fn default_section() -> Self {
        Section::Conversation
    }

    pub fn label(self) -> &'static str {
        match self {
            Section::Conversation => "Conversa",
            Section::Proxy => "Proxy",
            Section::Automation => "Automação",
            Section::Plugins => "Plugins",
            Section::Settings => "Configurações",
        }
    }

    pub fn note(self) -> &'static str {
        match self {
            Section::Conversation => "Conversa da sessão ativa com o agente.",
            Section::Proxy => "Atividade, telemetria, recursos e modelos do proxy NVIDIA.",
            Section::Automation => "Tarefas agendadas pelo harness e suas próximas execuções.",
            Section::Plugins => "Plugins e extensões registrados no harness.",
            Section::Settings => "Tema, modelos e conexão com o proxy.",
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

/// Telemetria resumida de um turno concluído do agente.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TurnStats {
    pub duration_ms: u64,
    pub ttft_ms: Option<u64>,
    pub output_tokens: usize,
    pub tool_calls: usize,
    pub model: String,
}

/// Estimativa rápida de tokens (~4 caracteres por token).
pub fn estimate_tokens(text: &str) -> usize {
    text.chars().count().div_ceil(4)
}

/// Rascunho de respostas de um conjunto de perguntas.
#[derive(Debug, Clone, Default)]
pub struct QuestionDraft {
    pub answers: HashMap<String, DraftAnswer>,
}

/// Entidade principal do app: guarda o estado do proxy e orquestra o polling.
pub struct Playground {
    pub client: Client,
    pub harness_api: Client,
    pub origin: String,
    pub backend: Arc<BackendManager>,
    pub backend_state: BackendState,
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
    /// Eventos de tool call recebidos pelo stream SSE da sessão ativa
    /// (qualquer `HostEvent` cujo tipo contém "tool"), na ordem de chegada.
    /// Renderizados como cartões colapsáveis na timeline da conversa.
    pub tool_events: Vec<HostEvent>,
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
    /// Identificador incremental do toast ativo para auto-dismiss seguro.
    pub toast_id: u64,
    /// Indica se o popover de seleção de modelo do compositor está aberto.
    pub model_picker_open: bool,
    /// Indica se o diálogo de referência rápida de atalhos está aberto.
    pub shortcuts_open: bool,
    /// Texto de busca no diálogo de atalhos.
    pub shortcuts_search: String,
    /// Handle de foco da busca no diálogo de atalhos.
    pub shortcuts_search_focus: FocusHandle,
    /// Entradas da raiz do workspace carregadas do host.
    pub workspace_files: Vec<WorkspaceEntry>,
    /// Indica se a listagem inicial do workspace já foi carregada.
    pub workspace_files_loaded: bool,
    /// Erro da última tentativa de listar o workspace.
    pub workspace_files_error: Option<String>,
    /// Diretórios expandidos na árvore de arquivos da rightbar.
    pub workspace_expanded_dirs: HashSet<String>,
    /// Filhos carregados por diretório expandido.
    pub workspace_dir_children: HashMap<String, Vec<WorkspaceEntry>>,
    /// Prévia do arquivo aberto no navegador de arquivos.
    pub workspace_preview: Option<WorkspaceFile>,
    /// Erro ao abrir um arquivo na prévia.
    pub workspace_preview_error: Option<String>,
    /// Texto de busca/filtro na aba Arquivos.
    pub workspace_search: String,
    /// Handle de foco da busca na aba Arquivos.
    pub workspace_search_focus: FocusHandle,
    /// Resultados de busca textual no workspace (`GET /workspace/search`).
    pub workspace_search_results: Option<Vec<WorkspaceMatch>>,
    /// Timestamp do último Escape durante geração para confirmar interrupção.
    pub last_escape_at: Option<Instant>,
    /// Sinaliza cancelamento para a thread SSE da sessão anterior.
    pub stream_stop: Arc<AtomicBool>,
    /// Início do turno atual em execução.
    pub turn_started_at: Option<Instant>,
    /// Instante do primeiro token recebido no turno atual.
    pub turn_first_token_at: Option<Instant>,
    /// Quantidade de chamadas de ferramentas acumuladas no turno atual.
    pub turn_tool_count: usize,
    /// Telemetria registrada por índice da mensagem do assistente na sessão atual.
    pub turn_stats: HashMap<usize, TurnStats>,
    /// Telemetria do último turno concluído na sessão atual.
    pub last_turn_stats: Option<TurnStats>,
    /// Popover detalhado de janela de contexto aberto no compositor.
    pub context_popover_open: bool,
}

impl Playground {
    pub fn new(cx: &mut Context<Self>) -> Self {
        Self::new_with_backend(Arc::new(BackendManager::from_env()), cx)
    }

    pub fn new_with_backend(backend: Arc<BackendManager>, cx: &mut Context<Self>) -> Self {
        let origin = discover_origin();
        let initial_endpoint = discover_endpoint();
        let mut playground = Self {
            client: Client::new(origin.clone()),
            harness_api: Client::with_token(
                initial_endpoint.base.clone(),
                initial_endpoint.token.clone(),
            ),
            origin,
            backend,
            backend_state: BackendState::Starting,
            section: Section::Conversation,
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
            host: HostClient::from_endpoint(initial_endpoint),
            host_online: false,
            sessions: Vec::new(),
            messages: Vec::new(),
            active_session: None,
            pending_approval: None,
            live_text: String::new(),
            tool_events: Vec::new(),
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
            layout: LayoutState::load().unwrap_or_default(),
            drag: None,
            rightbar_tab: RightbarTab::Files,
            sidebar_search: String::new(),
            sidebar_search_focus: cx.focus_handle(),
            toast_id: 0,
            model_picker_open: false,
            shortcuts_open: false,
            shortcuts_search: String::new(),
            shortcuts_search_focus: cx.focus_handle(),
            workspace_files: Vec::new(),
            workspace_files_loaded: false,
            workspace_files_error: None,
            workspace_expanded_dirs: HashSet::new(),
            workspace_dir_children: HashMap::new(),
            workspace_preview: None,
            workspace_preview_error: None,
            workspace_search: String::new(),
            workspace_search_focus: cx.focus_handle(),
            workspace_search_results: None,
            last_escape_at: None,
            stream_stop: Arc::new(AtomicBool::new(false)),
            turn_started_at: None,
            turn_first_token_at: None,
            turn_tool_count: 0,
            turn_stats: HashMap::new(),
            last_turn_stats: None,
            context_popover_open: false,
        };
        // Restaura o tema persistido junto do layout antes do primeiro frame.
        crate::theme::set_mode(crate::theme::ThemeMode::from_index(
            playground.layout.theme_mode,
        ));
        playground.start_backend_supervisor(cx);
        playground.start_polling(cx);
        playground
    }

    /// Conecta a um host existente ou inicia um processo isolado gerenciado,
    /// monitorando sua saúde e reconectando automaticamente com backoff.
    fn start_backend_supervisor(&mut self, cx: &mut Context<Self>) {
        let backend = Arc::clone(&self.backend);
        let host_client = self.host.clone();
        let harness_api = self.harness_api.clone();

        cx.spawn(async move |this, cx| {
            let mut attempt: u32 = 0;
            loop {
                let is_connected = this
                    .read_with(cx, |app: &Playground, _| app.backend_state.is_connected())
                    .unwrap_or(false);
                if is_connected {
                    let backend_check = Arc::clone(&backend);
                    let host_check = host_client.clone();
                    let alive = cx
                        .background_executor()
                        .spawn(async move {
                            backend_check.check_managed_alive() && host_check.health().is_ok()
                        })
                        .await;
                    if alive {
                        Timer::after(Duration::from_secs(2)).await;
                        continue;
                    }
                    attempt = 1;
                    let _ = this.update(cx, |app, cx| {
                        app.host_online = false;
                        app.backend_state = BackendState::Reconnecting {
                            attempt,
                            error: "conexão com o host local interrompida".to_string(),
                        };
                        cx.notify();
                    });
                }

                let backend_connect = Arc::clone(&backend);
                let result = cx
                    .background_executor()
                    .spawn(async move { backend_connect.ensure_connected() })
                    .await;

                match result {
                    Ok((endpoint, ownership, identity)) => {
                        attempt = 0;
                        host_client.update_endpoint(endpoint.clone());
                        harness_api.update_endpoint(endpoint.base.clone(), endpoint.token.clone());
                        let _ = this.update(cx, |app, cx| {
                            app.host_online = true;
                            app.backend_state = BackendState::Connected {
                                endpoint,
                                ownership,
                                identity,
                            };
                            if !app.workspace_files_loaded {
                                app.load_workspace_dir(None, cx);
                            }
                            cx.notify();
                        });
                    }
                    Err(error) => {
                        attempt = attempt.saturating_add(1);
                        let backoff_ms = match attempt {
                            1 => 250,
                            2 => 500,
                            3 => 1000,
                            4 => 2000,
                            _ => 5000,
                        };
                        let state = if attempt >= 6 {
                            BackendState::Failed {
                                error: error.clone(),
                            }
                        } else {
                            BackendState::Reconnecting {
                                attempt,
                                error: error.clone(),
                            }
                        };
                        let _ = this.update(cx, |app, cx| {
                            app.host_online = false;
                            app.backend_state = state;
                            cx.notify();
                        });
                        if attempt >= 6 {
                            Timer::after(Duration::from_secs(10)).await;
                        } else {
                            Timer::after(Duration::from_millis(backoff_ms)).await;
                        }
                    }
                }
            }
        })
        .detach();
    }

    /// Força reconexão ou reinício imediato do backend local pela UI.
    pub fn reconnect_backend(&mut self, cx: &mut Context<Self>) {
        if matches!(self.backend_state, BackendState::Starting) {
            return;
        }
        self.backend_state = BackendState::Starting;
        cx.notify();

        let backend = Arc::clone(&self.backend);
        let host_client = self.host.clone();
        let harness_api = self.harness_api.clone();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { backend.restart() })
                .await;
            let _ = this.update(cx, |app, cx| {
                match result {
                    Ok((endpoint, ownership, identity)) => {
                        host_client.update_endpoint(endpoint.clone());
                        harness_api.update_endpoint(endpoint.base.clone(), endpoint.token.clone());
                        app.host_online = true;
                        app.backend_state = BackendState::Connected {
                            endpoint,
                            ownership,
                            identity,
                        };
                        app.notify_toast("Host local reconectado.", cx);
                    }
                    Err(error) => {
                        app.host_online = false;
                        app.backend_state = BackendState::Failed {
                            error: error.clone(),
                        };
                        app.notify_toast(format!("Falha ao iniciar host: {error}"), cx);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn start_polling(&mut self, cx: &mut Context<Self>) {
        let proxy_client = self.client.clone();
        let host_client = self.host.clone();
        let harness_api = self.harness_api.clone();
        cx.spawn(async move |this, cx| {
            let mut proxy_offline_ticks: u32 = 0;
            loop {
                let check_proxy = proxy_offline_ticks == 0 || proxy_offline_ticks % 3 == 0;
                let (
                    wants_resources,
                    wants_harness,
                    wants_plan,
                    wants_approvals,
                    wants_schedules,
                    wants_deliverables,
                    host_ready,
                    active_session,
                ) = this
                    .read_with(cx, |app: &Playground, _| {
                        (
                            app.section == Section::Proxy,
                            app.section == Section::Proxy || app.section == Section::Plugins,
                            app.layout.rightbar_shown && app.rightbar_tab == RightbarTab::Plan,
                            app.section == Section::Conversation
                                || (app.layout.rightbar_shown
                                    && app.rightbar_tab == RightbarTab::Approvals),
                            app.section == Section::Automation,
                            app.layout.rightbar_shown
                                && app.rightbar_tab == RightbarTab::Deliverables,
                            app.backend_state.is_connected(),
                            app.active_session.clone(),
                        )
                    })
                    .unwrap_or((false, false, false, false, false, false, false, None));

                // Dispara todas as chamadas independentes em paralelo no executor.
                let state_task = if check_proxy {
                    let c = proxy_client.clone();
                    Some(cx.background_executor().spawn(async move { c.state() }))
                } else {
                    None
                };
                let telemetry_task = if check_proxy && proxy_offline_ticks == 0 {
                    let c = proxy_client.clone();
                    Some(cx.background_executor().spawn(async move { c.telemetry() }))
                } else {
                    None
                };
                let logs_task = if check_proxy && proxy_offline_ticks == 0 {
                    let c = proxy_client.clone();
                    Some(cx.background_executor().spawn(async move { c.logs() }))
                } else {
                    None
                };
                let models_task = if check_proxy && proxy_offline_ticks == 0 {
                    let c = proxy_client.clone();
                    Some(cx.background_executor().spawn(async move { c.models() }))
                } else {
                    None
                };
                let orchestrator_task = if check_proxy && proxy_offline_ticks == 0 {
                    let c = proxy_client.clone();
                    Some(
                        cx.background_executor()
                            .spawn(async move { c.orchestrator() }),
                    )
                } else {
                    None
                };
                let benchmarks_task = if check_proxy && proxy_offline_ticks == 0 {
                    let c = proxy_client.clone();
                    Some(
                        cx.background_executor()
                            .spawn(async move { c.benchmarks() }),
                    )
                } else {
                    None
                };
                let resources_task = if check_proxy && wants_resources && proxy_offline_ticks == 0 {
                    let c = proxy_client.clone();
                    Some(cx.background_executor().spawn(async move { c.resources() }))
                } else {
                    None
                };

                let host_task = if host_ready {
                    let hc = host_client.clone();
                    Some(cx.background_executor().spawn(async move {
                        let sessions = hc.sessions();
                        let conversation = match active_session {
                            Some(session) => {
                                let messages = hc.messages(&session).ok();
                                let approval = hc.pending_approval(&session).ok().flatten();
                                Some((messages, approval))
                            }
                            None => None,
                        };
                        (sessions, conversation)
                    }))
                } else {
                    None
                };

                let plan_task = if host_ready && wants_plan {
                    let c = harness_api.clone();
                    Some(
                        cx.background_executor()
                            .spawn(async move { c.planner_state() }),
                    )
                } else {
                    None
                };
                let harness_tasks = if host_ready && wants_harness {
                    let c1 = harness_api.clone();
                    let c2 = harness_api.clone();
                    let c3 = harness_api.clone();
                    Some((
                        cx.background_executor().spawn(async move { c1.skills() }),
                        cx.background_executor()
                            .spawn(async move { c2.mcp_servers() }),
                        cx.background_executor().spawn(async move { c3.tools() }),
                    ))
                } else {
                    None
                };
                let approval_tasks = if host_ready && wants_approvals {
                    let c1 = harness_api.clone();
                    let c2 = harness_api.clone();
                    Some((
                        cx.background_executor()
                            .spawn(async move { c1.approvals() }),
                        cx.background_executor()
                            .spawn(async move { c2.questions() }),
                    ))
                } else {
                    None
                };
                let schedule_task = if host_ready && wants_schedules {
                    let c = harness_api.clone();
                    Some(cx.background_executor().spawn(async move { c.schedules() }))
                } else {
                    None
                };
                let deliverable_task = if host_ready && wants_deliverables {
                    let c = harness_api.clone();
                    Some(
                        cx.background_executor()
                            .spawn(async move { c.deliverables() }),
                    )
                } else {
                    None
                };

                let state = match state_task {
                    Some(t) => Some(t.await),
                    None => None,
                };
                let telemetry = match telemetry_task {
                    Some(t) => Some(t.await),
                    None => None,
                };
                let logs = match logs_task {
                    Some(t) => Some(t.await),
                    None => None,
                };
                let models = match models_task {
                    Some(t) => Some(t.await),
                    None => None,
                };
                let orchestrator = match orchestrator_task {
                    Some(t) => Some(t.await),
                    None => None,
                };
                let benchmarks = match benchmarks_task {
                    Some(t) => Some(t.await),
                    None => None,
                };
                let resources = match resources_task {
                    Some(t) => Some(t.await),
                    None => None,
                };
                let host = match host_task {
                    Some(t) => Some(t.await),
                    None => None,
                };
                let plan = match plan_task {
                    Some(t) => Some(t.await),
                    None => None,
                };
                let harness = match harness_tasks {
                    Some((s, srv, tls)) => Some((s.await, srv.await, tls.await)),
                    None => None,
                };
                let approvals = match approval_tasks {
                    Some((p, q)) => Some((p.await, q.await)),
                    None => None,
                };
                let schedules = match schedule_task {
                    Some(t) => Some(t.await),
                    None => None,
                };
                let deliverables = match deliverable_task {
                    Some(t) => Some(t.await),
                    None => None,
                };

                if let Some(ref st) = state {
                    if st.is_ok() {
                        proxy_offline_ticks = 0;
                    } else {
                        proxy_offline_ticks = proxy_offline_ticks.saturating_add(1);
                    }
                } else {
                    proxy_offline_ticks = proxy_offline_ticks.saturating_add(1);
                }

                let _ = this.update(cx, |app, cx| {
                    if let Some(state) = state {
                        app.online = state.is_ok();
                        if let Ok(state) = state {
                            app.state = Some(state);
                        }
                    }
                    if let Some(Ok(telemetry)) = telemetry {
                        app.telemetry = Some(telemetry);
                    }
                    if let Some(Ok(logs)) = logs {
                        app.logs = logs.logs;
                    }
                    if let Some(Ok(models)) = models {
                        app.models = models.data;
                    }
                    if let Some(orchestrator) = orchestrator {
                        match orchestrator {
                            Ok(snapshot) => {
                                app.orchestrator = Some(snapshot);
                                app.orchestrator_error = None;
                            }
                            Err(error) => app.orchestrator_error = Some(error),
                        }
                    }
                    if let Some(benchmarks) = benchmarks {
                        match benchmarks {
                            Ok(snapshot) => {
                                app.benchmarks = Some(snapshot);
                                app.benchmarks_error = None;
                            }
                            Err(error) => app.benchmarks_error = Some(error),
                        }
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
                        if app.host_online && !app.workspace_files_loaded {
                            app.load_workspace_dir(None, cx);
                        }
                        if let Ok(sessions) = sessions {
                            app.sessions = sessions;
                        }
                        if let Some((messages, approval)) = conversation {
                            app.pending_approval = approval;
                            if let Some(messages) = messages {
                                if !app.sending {
                                    app.messages = messages;
                                } else if app.live_text.is_empty()
                                    && app
                                        .turn_started_at
                                        .is_some_and(|t| t.elapsed() > Duration::from_secs(4))
                                {
                                    let session_idle = app
                                        .active_session
                                        .as_deref()
                                        .and_then(|id| app.sessions.iter().find(|s| s.id == id))
                                        .is_some_and(|s| {
                                            s.status == "idle" || s.status == "failed"
                                        });
                                    let has_new_assistant = messages.len() > app.messages.len()
                                        && messages.last().is_some_and(|m| m.role == "assistant");
                                    if session_idle && has_new_assistant {
                                        let duration_ms = app
                                            .turn_started_at
                                            .map(|t| t.elapsed().as_millis() as u64)
                                            .unwrap_or(0);
                                        let output_tokens = messages
                                            .last()
                                            .map(|m| estimate_tokens(&m.text))
                                            .unwrap_or(0);
                                        let stats = TurnStats {
                                            duration_ms,
                                            ttft_ms: None,
                                            output_tokens,
                                            tool_calls: app.turn_tool_count,
                                            model: app.active_model_label(),
                                        };
                                        app.last_turn_stats = Some(stats.clone());
                                        app.turn_stats.insert(messages.len() - 1, stats);
                                        app.messages = messages;
                                        app.sending = false;
                                        app.turn_started_at = None;
                                        app.tool_events.clear();
                                    }
                                }
                            }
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

    /// Exibe uma notificação temporária (toast) e agenda o fechamento automático.
    pub fn notify_toast(&mut self, message: impl Into<String>, cx: &mut Context<Self>) {
        self.toast_id = self.toast_id.wrapping_add(1);
        let current_id = self.toast_id;
        self.message = Some(message.into());
        cx.notify();
        cx.spawn(async move |this, cx| {
            Timer::after(Duration::from_secs(4)).await;
            let _ = this.update(cx, |app, cx| {
                if app.toast_id == current_id {
                    app.message = None;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Fecha imediatamente o toast ativo.
    pub fn dismiss_toast(&mut self, cx: &mut Context<Self>) {
        if self.message.take().is_some() {
            cx.notify();
        }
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
                let msg = match result {
                    Ok(message) => message,
                    Err(error) => format!("Falhou: {}", error),
                };
                app.notify_toast(msg, cx);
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
        let client = self.harness_api.clone();
        let approval_id = id.clone();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { client.approve(&approval_id, approved) })
                .await;
            let _ = this.update(cx, |app, cx| {
                if result.is_ok() {
                    if let Some(list) = &mut app.approvals {
                        list.retain(|item| item.id != id);
                    }
                    if app
                        .pending_approval
                        .as_ref()
                        .is_some_and(|pending| pending.id == id)
                    {
                        app.pending_approval = None;
                    }
                }
                let msg = match result {
                    Ok(_) if approved => "Tool aprovada.".to_string(),
                    Ok(_) => "Tool recusada.".to_string(),
                    Err(error) => format!("Falha na aprovação: {}", error),
                };
                app.notify_toast(msg, cx);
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
            self.notify_toast("Selecione uma opção ou escreva uma resposta livre.", cx);
            return;
        }

        let client = self.harness_api.clone();
        let set_id = set_id.to_string();
        let request_id = set_id.clone();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { client.answer_question(&request_id, &answers) })
                .await;
            let _ = this.update(cx, |app, cx| {
                let msg = match result {
                    Ok(_) => {
                        app.question_drafts.remove(&set_id);
                        "Resposta enviada ao agente.".to_string()
                    }
                    Err(error) => format!("Falha ao responder: {}", error),
                };
                app.notify_toast(msg, cx);
            });
        })
        .detach();
    }

    /// Modelo ativo em texto curto (seleção manual, modelo da sessão ou Automático).
    pub fn active_model_label(&self) -> String {
        let session_model = self
            .active_session
            .as_deref()
            .and_then(|id| self.sessions.iter().find(|s| s.id == id))
            .map(|s| s.model.as_str());
        self.selected_model
            .as_deref()
            .or(session_model)
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .map(|v| v.rsplit('/').next().unwrap_or(v).to_string())
            .unwrap_or_else(|| "Automático".to_string())
    }

    /// Limite da janela de contexto do modelo ativo (fallback: 128k tokens).
    pub fn active_context_limit(&self) -> usize {
        let session_model = self
            .active_session
            .as_deref()
            .and_then(|id| self.sessions.iter().find(|s| s.id == id))
            .map(|s| s.model.as_str());
        let target = self
            .selected_model
            .as_deref()
            .or(session_model)
            .map(str::trim)
            .filter(|v| !v.is_empty());

        if let Some(target) = target
            && let Some(found) = self
                .models
                .iter()
                .find(|m| m.id == target || m.id.ends_with(target))
            && let Some(ctx) = found.context_length
            && ctx > 0
        {
            return ctx as usize;
        }
        128_000
    }

    /// Tokens estimados ocupados na janela de contexto atual (mensagens + streaming + rascunho).
    pub fn estimated_context_tokens(&self) -> usize {
        let history_tokens: usize = self
            .messages
            .iter()
            .map(|m| estimate_tokens(&m.text) + 16)
            .sum();
        let live_tokens = estimate_tokens(&self.live_text);
        let draft_tokens = estimate_tokens(&self.draft);
        history_tokens + live_tokens + draft_tokens
    }

    /// Tempo decorrido do turno atual em milissegundos, quando em execução.
    pub fn elapsed_turn_ms(&self) -> Option<u64> {
        self.turn_started_at
            .map(|started| started.elapsed().as_millis() as u64)
    }

    /// Cria uma sessão nova no host local e abre sua conversa.
    pub fn create_session(&mut self, cx: &mut Context<Self>) {
        self.section = Section::Conversation;
        self.layout.narrow_expanded = false;
        self.model_picker_open = false;
        self.context_popover_open = false;
        let client = self.host.clone();
        let model = self.selected_model.clone();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { client.create_session(Some("Nova sessão"), model.as_deref()) })
                .await;
            let _ = this.update(cx, |app, cx| match result {
                Ok(session) => {
                    let id = session.id.clone();
                    app.active_session = Some(id.clone());
                    app.messages.clear();
                    app.pending_approval = None;
                    app.live_text.clear();
                    app.tool_events.clear();
                    app.turn_started_at = None;
                    app.turn_first_token_at = None;
                    app.turn_tool_count = 0;
                    app.turn_stats.clear();
                    app.last_turn_stats = None;
                    if !app.sessions.iter().any(|existing| existing.id == id) {
                        app.sessions.insert(0, session);
                    }
                    app.open_stream(id, cx);
                    app.notify_toast("Nova sessão criada.", cx);
                }
                Err(error) => {
                    app.notify_toast(format!("Falha ao criar a sessão: {}", error), cx);
                }
            });
        })
        .detach();
    }

    /// Cria uma sessão nova (se necessário) e envia uma mensagem nela.
    pub fn create_session_and_send(&mut self, text: String, cx: &mut Context<Self>) {
        let trimmed = text.trim().to_string();
        if trimmed.is_empty() || self.sending {
            return;
        }
        self.section = Section::Conversation;
        self.layout.narrow_expanded = false;
        self.model_picker_open = false;
        self.context_popover_open = false;
        self.sending = true;
        self.turn_started_at = Some(Instant::now());
        self.turn_first_token_at = None;
        self.turn_tool_count = 0;
        self.draft.clear();
        self.live_text.clear();
        self.tool_events.clear();
        self.messages.clear();
        self.messages.push(HostMessage {
            role: "user".to_string(),
            text: trimmed.clone(),
        });
        crate::ui::conversation::scroll_to_bottom();
        cx.notify();

        let client = self.host.clone();
        let model = self.selected_model.clone();
        cx.spawn(async move |this, cx| {
            let create_client = client.clone();
            let create_model = model.clone();
            let created = cx
                .background_executor()
                .spawn(async move {
                    create_client.create_session(Some("Nova sessão"), create_model.as_deref())
                })
                .await;

            let session = match created {
                Ok(session) => session,
                Err(error) => {
                    let _ = this.update(cx, |app, cx| {
                        app.sending = false;
                        app.turn_started_at = None;
                        app.messages.clear();
                        app.draft = trimmed;
                        app.notify_toast(format!("Falha ao criar a sessão: {}", error), cx);
                        cx.notify();
                    });
                    return;
                }
            };

            let id = session.id.clone();
            let _ = this.update(cx, |app, cx| {
                app.active_session = Some(id.clone());
                if !app.sessions.iter().any(|existing| existing.id == id) {
                    app.sessions.insert(0, session);
                }
                // Abre o stream SSE antes de disparar o POST para não perder deltas iniciais.
                app.open_stream(id.clone(), cx);
                cx.notify();
            });

            let send_client = client.clone();
            let send_id = id.clone();
            let send_text = trimmed.clone();
            let send_model = model;
            let result = cx
                .background_executor()
                .spawn(async move {
                    send_client.send_message(&send_id, &send_text, send_model.as_deref())
                })
                .await;

            if let Err(error) = result {
                let _ = this.update(cx, |app, cx| {
                    app.sending = false;
                    app.turn_started_at = None;
                    app.messages.clear();
                    app.draft = trimmed;
                    app.notify_toast(format!("Falha ao enviar: {}", error), cx);
                    cx.notify();
                });
            }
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
            let _ = this.update(cx, |app, cx| match result {
                Ok(()) => {
                    app.pending_approval = None;
                    let msg = if approved {
                        "Tool aprovada."
                    } else {
                        "Tool recusada."
                    };
                    app.notify_toast(msg, cx);
                }
                Err(error) => {
                    app.notify_toast(format!("Falha na aprovação: {}", error), cx);
                }
            });
        })
        .detach();
    }

    /// Seleciona uma sessão, carrega o histórico imediato e abre o stream SSE.
    pub fn select_session(&mut self, id: String, cx: &mut Context<Self>) {
        let changed = self.active_session.as_deref() != Some(id.as_str());
        self.section = Section::Conversation;
        self.layout.narrow_expanded = false;
        self.model_picker_open = false;
        self.context_popover_open = false;
        self.active_session = Some(id.clone());
        if changed {
            self.messages.clear();
            self.pending_approval = None;
            self.live_text.clear();
            self.tool_events.clear();
            self.sending = false;
            self.turn_started_at = None;
            self.turn_first_token_at = None;
            self.turn_tool_count = 0;
            self.turn_stats.clear();
            self.last_turn_stats = None;
        }
        self.open_stream(id.clone(), cx);
        cx.notify();

        if changed {
            let client = self.host.clone();
            cx.spawn(async move |this, cx| {
                let target = id.clone();
                let (messages, approval) = cx
                    .background_executor()
                    .spawn(async move {
                        let messages = client.messages(&target).ok();
                        let approval = client.pending_approval(&target).ok().flatten();
                        (messages, approval)
                    })
                    .await;
                let _ = this.update(cx, |app, cx| {
                    if app.active_session.as_deref() == Some(id.as_str()) {
                        if let Some(messages) = messages {
                            app.messages = messages;
                        }
                        app.pending_approval = approval;
                        cx.notify();
                    }
                });
            })
            .detach();
        }
    }

    /// Abre (ou troca) o stream SSE da sessão com reconexão automática via `Last-Event-ID`.
    fn open_stream(&mut self, session: String, cx: &mut Context<Self>) {
        if self.stream_session.as_deref() == Some(session.as_str()) {
            return;
        }
        self.stream_stop.store(true, Ordering::Relaxed);
        let stop = Arc::new(AtomicBool::new(false));
        self.stream_stop = stop.clone();
        self.stream_session = Some(session.clone());
        self.live_text.clear();
        self.tool_events.clear();

        let buffer = Arc::new(Mutex::new(Vec::new()));
        self.events = buffer.clone();
        let client = self.host.clone();
        let session_for_thread = session.clone();
        std::thread::spawn(move || {
            let mut last_id: Option<u64> = None;
            while !stop.load(Ordering::Relaxed) {
                let _ = client.stream_events_after(&session_for_thread, last_id, |event| {
                    if event.id > 0 {
                        last_id = Some(event.id);
                    }
                    if let Ok(mut queue) = buffer.lock() {
                        queue.push(event);
                    }
                });
                if stop.load(Ordering::Relaxed) {
                    break;
                }
                std::thread::sleep(Duration::from_millis(350));
            }
        });

        let watched_session = session;
        cx.spawn(async move |this, cx| {
            let mut tick_count: u8 = 0;
            loop {
                Timer::after(Duration::from_millis(25)).await;
                tick_count = tick_count.wrapping_add(1);
                let still_active = this
                    .read_with(cx, |app: &Playground, _| {
                        app.stream_session.as_deref() == Some(watched_session.as_str())
                    })
                    .unwrap_or(false);
                if !still_active {
                    break;
                }
                let (drained, is_sending) = this
                    .read_with(cx, |app: &Playground, _| {
                        let mut queue =
                            app.events.lock().unwrap_or_else(|error| error.into_inner());
                        (std::mem::take(&mut *queue), app.sending)
                    })
                    .unwrap_or((Vec::new(), false));
                if drained.is_empty() {
                    if is_sending && tick_count % 4 == 0 {
                        let _ = this.update(cx, |_app, cx| {
                            cx.notify();
                        });
                    }
                    continue;
                }
                let _ = this.update(cx, |app, cx| {
                    let mut refresh_messages = false;
                    let mut refresh_approval = false;
                    let mut finished_stats: Option<TurnStats> = None;
                    for event in drained {
                        match event.kind.as_str() {
                            "agent.started" => {
                                app.sending = true;
                                app.live_text.clear();
                                app.tool_events.clear();
                                app.turn_started_at = Some(Instant::now());
                                app.turn_first_token_at = None;
                                app.turn_tool_count = 0;
                            }
                            "assistant.delta" => {
                                if !app.sending {
                                    continue;
                                }
                                if let Some(text) =
                                    event.data.get("text").and_then(|value| value.as_str())
                                {
                                    if app.turn_first_token_at.is_none() && !text.is_empty() {
                                        app.turn_first_token_at = Some(Instant::now());
                                    }
                                    app.live_text.push_str(text);
                                    crate::ui::conversation::scroll_if_following();
                                }
                            }
                            "agent.done" | "agent.finished" => {
                                let duration_ms = app
                                    .turn_started_at
                                    .map(|started| started.elapsed().as_millis() as u64)
                                    .unwrap_or(0);
                                let ttft_ms = app.turn_started_at.and_then(|started| {
                                    app.turn_first_token_at.map(|first| {
                                        first.saturating_duration_since(started).as_millis() as u64
                                    })
                                });
                                let stats = TurnStats {
                                    duration_ms,
                                    ttft_ms,
                                    output_tokens: estimate_tokens(&app.live_text),
                                    tool_calls: app.turn_tool_count,
                                    model: app.active_model_label(),
                                };
                                app.last_turn_stats = Some(stats.clone());
                                finished_stats = Some(stats);
                                app.sending = false;
                                app.turn_started_at = None;
                                refresh_messages = true;
                            }
                            "agent.error" => {
                                app.sending = false;
                                app.turn_started_at = None;
                                let message = event
                                    .data
                                    .get("message")
                                    .and_then(|value| value.as_str())
                                    .unwrap_or("erro desconhecido");
                                app.notify_toast(format!("O agente falhou: {}", message), cx);
                            }
                            "approval.requested" | "approval.resolved" => {
                                refresh_approval = true;
                            }
                            other => {
                                if other.contains("tool") && app.sending {
                                    if other.contains("call") {
                                        app.turn_tool_count += 1;
                                    }
                                    app.tool_events.push(event);
                                    const TOOL_EVENTS_LIMIT: usize = 200;
                                    if app.tool_events.len() > TOOL_EVENTS_LIMIT {
                                        let excess = app.tool_events.len() - TOOL_EVENTS_LIMIT;
                                        app.tool_events.drain(..excess);
                                    }
                                    crate::ui::conversation::scroll_if_following();
                                }
                            }
                        }
                    }
                    if refresh_approval {
                        let client = app.host.clone();
                        let session_id = watched_session.clone();
                        let expected_session = watched_session.clone();
                        cx.spawn(async move |this, cx| {
                            let approval = cx
                                .background_executor()
                                .spawn(async move {
                                    client.pending_approval(&session_id).ok().flatten()
                                })
                                .await;
                            let _ = this.update(cx, |app, cx| {
                                if app.active_session.as_deref() == Some(expected_session.as_str())
                                {
                                    app.pending_approval = approval;
                                    cx.notify();
                                }
                            });
                        })
                        .detach();
                    }
                    if refresh_messages {
                        let client = app.host.clone();
                        let session_id = watched_session.clone();
                        let expected_session = watched_session.clone();
                        let stats_for_msg = finished_stats;
                        cx.spawn(async move |this, cx| {
                            let msgs = cx
                                .background_executor()
                                .spawn(async move { client.messages(&session_id).ok() })
                                .await;
                            let _ = this.update(cx, |app, cx| {
                                if app.active_session.as_deref() == Some(expected_session.as_str())
                                {
                                    if let Some(msgs) = msgs {
                                        if let Some(mut stats) = stats_for_msg
                                            && let Some(idx) =
                                                msgs.iter().rposition(|m| m.role == "assistant")
                                        {
                                            if stats.output_tokens == 0 {
                                                stats.output_tokens =
                                                    estimate_tokens(&msgs[idx].text);
                                            }
                                            app.last_turn_stats = Some(stats.clone());
                                            app.turn_stats.insert(idx, stats);
                                        }
                                        app.messages = msgs;
                                        app.live_text.clear();
                                        app.tool_events.clear();
                                    }
                                    cx.notify();
                                }
                            });
                        })
                        .detach();
                    }
                    cx.notify();
                });
            }
        })
        .detach();
    }

    /// Interrompe a geração em curso na sessão ativa.
    pub fn cancel_generation(&mut self, cx: &mut Context<Self>) {
        let Some(session) = self.active_session.clone() else {
            self.sending = false;
            self.turn_started_at = None;
            cx.notify();
            return;
        };
        self.sending = false;
        self.turn_started_at = None;
        let client = self.host.clone();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { client.cancel(&session) })
                .await;
            let _ = this.update(cx, |app, cx| {
                let msg = match result {
                    Ok(()) => "Geração interrompida.".to_string(),
                    Err(error) => format!("Falha ao interromper: {}", error),
                };
                app.notify_toast(msg, cx);
            });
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
                self.notify_toast("Terminal iniciado.", cx);
            }
            Err(error) => {
                self.notify_toast(format!("Falha ao iniciar o terminal: {}", error), cx);
            }
        }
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
                self.notify_toast(status, cx);
            }
        }
    }

    /// Envia o texto do compositor para a sessão ativa (ou cria uma automaticamente).
    pub fn send_draft(&mut self, cx: &mut Context<Self>) {
        let text = self.draft.trim().to_string();
        if text.is_empty() || self.sending {
            return;
        }
        let Some(session) = self.active_session.clone() else {
            self.create_session_and_send(text, cx);
            return;
        };

        self.draft.clear();
        self.live_text.clear();
        self.tool_events.clear();
        self.model_picker_open = false;
        self.context_popover_open = false;
        self.sending = true;
        self.turn_started_at = Some(Instant::now());
        self.turn_first_token_at = None;
        self.turn_tool_count = 0;
        // Mostra a mensagem imediatamente na timeline antes do round-trip HTTP.
        self.messages.push(HostMessage {
            role: "user".to_string(),
            text: text.clone(),
        });
        crate::ui::conversation::scroll_to_bottom();
        self.open_stream(session.clone(), cx);
        cx.notify();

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
            if let Err(error) = result {
                let _ = this.update(cx, |app, cx| {
                    app.sending = false;
                    app.turn_started_at = None;
                    if app
                        .messages
                        .last()
                        .is_some_and(|last| last.role == "user" && last.text == text)
                    {
                        app.messages.pop();
                    }
                    app.draft = text.clone();
                    app.notify_toast(format!("Falha ao enviar: {}", error), cx);
                });
            }
        })
        .detach();
    }

    /// Carrega a listagem da raiz ou de um subdiretório do workspace no host.
    pub fn load_workspace_dir(&mut self, dir: Option<String>, cx: &mut Context<Self>) {
        if dir.is_none() {
            self.workspace_files_loaded = true;
            self.workspace_files_error = None;
        }
        let client = self.host.clone();
        cx.spawn(async move |this, cx| {
            let dir_for_req = dir.clone();
            let result = cx
                .background_executor()
                .spawn(async move { client.workspace_files(dir_for_req.as_deref(), Some(1)) })
                .await;
            let _ = this.update(cx, |app, cx| {
                match result {
                    Ok(mut listing) => {
                        crate::ui::files::sort_entries(&mut listing.entries);
                        match dir {
                            None => {
                                app.workspace_files = listing.entries;
                                app.workspace_files_error = None;
                            }
                            Some(path) => {
                                app.workspace_dir_children.insert(path, listing.entries);
                            }
                        }
                    }
                    Err(error) => {
                        if dir.is_none() {
                            app.workspace_files_error = Some(error);
                        } else {
                            app.notify_toast(format!("Falha ao listar diretório: {}", error), cx);
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Expande ou recolhe um diretório na árvore de arquivos da rightbar.
    pub fn toggle_workspace_dir(&mut self, dir: String, cx: &mut Context<Self>) {
        if !self.workspace_expanded_dirs.remove(&dir) {
            self.workspace_expanded_dirs.insert(dir.clone());
            if !self.workspace_dir_children.contains_key(&dir) {
                self.load_workspace_dir(Some(dir), cx);
            }
        }
        cx.notify();
    }

    /// Abre a prévia de um arquivo do workspace na aba `Arquivos`.
    pub fn open_workspace_file(&mut self, path: String, cx: &mut Context<Self>) {
        self.workspace_preview_error = None;
        let client = self.host.clone();
        cx.spawn(async move |this, cx| {
            let target = path.clone();
            let result = cx
                .background_executor()
                .spawn(async move { client.workspace_file(&target) })
                .await;
            let _ = this.update(cx, |app, cx| {
                match result {
                    Ok(file) => {
                        app.workspace_preview = Some(file);
                        app.workspace_preview_error = None;
                    }
                    Err(error) => {
                        app.workspace_preview_error =
                            Some(format!("Não foi possível abrir `{}`: {}", path, error));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Fecha a prévia de arquivo e volta para a árvore do workspace.
    pub fn close_workspace_file(&mut self, cx: &mut Context<Self>) {
        self.workspace_preview = None;
        self.workspace_preview_error = None;
        cx.notify();
    }

    /// Executa busca textual nos arquivos do workspace (`GET /workspace/search`).
    pub fn search_workspace(&mut self, cx: &mut Context<Self>) {
        let query = self.workspace_search.trim().to_string();
        if query.is_empty() {
            self.workspace_search_results = None;
            cx.notify();
            return;
        }
        let client = self.host.clone();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { client.workspace_search(&query, None, Some(60)) })
                .await;
            let _ = this.update(cx, |app, cx| {
                match result {
                    Ok(matches) => {
                        app.workspace_search_results = Some(matches);
                    }
                    Err(error) => {
                        app.notify_toast(format!("Falha na busca: {}", error), cx);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Insere uma menção `@caminho` no compositor e foca o campo.
    pub fn insert_mention_into_composer(
        &mut self,
        path: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let token = crate::ui::composer::format_mention_token(path);
        if !self.draft.is_empty() && !self.draft.ends_with([' ', '\n']) {
            self.draft.push(' ');
        }
        self.draft.push_str(&token);
        self.section = Section::Conversation;
        self.focus.focus(window);
        cx.notify();
    }

    /// Abre ou fecha o diálogo de referência rápida de atalhos (`Ctrl+/`).
    pub fn toggle_shortcuts_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.shortcuts_open = !self.shortcuts_open;
        if self.shortcuts_open {
            self.model_picker_open = false;
            self.shortcuts_search.clear();
            self.shortcuts_search_focus.focus(window);
        } else {
            self.shortcuts_search.clear();
        }
        cx.notify();
    }
}

impl Render for Playground {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let width = f32::from(window.viewport_size().width);
        if (self.layout.viewport_width - width).abs() > 1.0 {
            self.layout.set_viewport_width(width);
        }
        // Persiste o tema junto do layout: trocas em runtime gravam no boot
        // do próximo ciclo de persistência, mas nunca durante o arrasto ativo.
        let mode_index = crate::theme::mode().index();
        if self.layout.theme_mode != mode_index {
            self.layout.theme_mode = mode_index;
            self.layout.dirty = true;
        }
        if self.drag.is_none() {
            self.layout.persist();
        }

        let palette = crate::theme::palette();
        div()
            .flex()
            .size_full()
            .bg(palette.bg_base)
            .text_color(palette.label_primary)
            .key_context("Root")
            .on_key_down(cx.listener(Self::on_root_key))
            .child(crate::ui::shell::frame(self, window, cx))
    }
}

impl Playground {
    /// Atalhos globais e arbitração de Escape em camadas (estilo Apple).
    fn on_root_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let modifiers = event.keystroke.modifiers;
        let accel = modifiers.control || modifiers.platform;
        let key = event.keystroke.key.as_str();

        if accel {
            match key {
                "n" => {
                    cx.stop_propagation();
                    self.create_session(cx);
                    self.focus.focus(window);
                    return;
                }
                "b" => {
                    cx.stop_propagation();
                    self.layout.toggle_sidebar();
                    cx.notify();
                    return;
                }
                "j" | "\\" => {
                    cx.stop_propagation();
                    if self.layout.rightbar_shown {
                        self.layout.close_rightbar();
                    } else {
                        self.layout
                            .open_rightbar(crate::ui::layout::RightbarMode::Normal);
                    }
                    cx.notify();
                    return;
                }
                "," => {
                    cx.stop_propagation();
                    self.section = if self.section == Section::Settings {
                        Section::Conversation
                    } else {
                        Section::Settings
                    };
                    cx.notify();
                    return;
                }
                "k" => {
                    cx.stop_propagation();
                    if self.layout.is_narrow() {
                        self.layout.narrow_expanded = true;
                    } else if self.layout.sidebar == 0.0 {
                        self.layout.toggle_sidebar();
                    }
                    self.sidebar_search_focus.focus(window);
                    cx.notify();
                    return;
                }
                "/" => {
                    cx.stop_propagation();
                    self.toggle_shortcuts_dialog(window, cx);
                    return;
                }
                _ => {}
            }
        }

        if key == "escape" {
            if self.shortcuts_open {
                self.shortcuts_open = false;
                self.shortcuts_search.clear();
                cx.stop_propagation();
                cx.notify();
            } else if self.context_popover_open {
                self.context_popover_open = false;
                cx.stop_propagation();
                cx.notify();
            } else if self.model_picker_open {
                self.model_picker_open = false;
                cx.stop_propagation();
                cx.notify();
            } else if self.layout.narrow_expanded {
                self.layout.narrow_expanded = false;
                cx.stop_propagation();
                cx.notify();
            } else if self.layout.rightbar_fullscreen {
                self.layout
                    .open_rightbar(crate::ui::layout::RightbarMode::Normal);
                cx.stop_propagation();
                cx.notify();
            } else if self.layout.rightbar_shown && crate::ui::shell::columns(self).rightbar == 0.0
            {
                self.layout.close_rightbar();
                cx.stop_propagation();
                cx.notify();
            } else if self.sending || !self.live_text.is_empty() {
                let now = std::time::Instant::now();
                let confirmed = self
                    .last_escape_at
                    .is_some_and(|prev| now.duration_since(prev) <= Duration::from_millis(1500));
                if confirmed {
                    self.last_escape_at = None;
                    self.cancel_generation(cx);
                } else {
                    self.last_escape_at = Some(now);
                    self.notify_toast("Pressione Esc novamente para interromper.", cx);
                }
                cx.stop_propagation();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn conversation_is_the_default_section() {
        assert_eq!(Section::default_section(), Section::Conversation);
        assert!(!Section::Conversation.is_global());
    }

    #[test]
    fn navigation_lists_the_dsh_panels_in_order() {
        assert_eq!(
            Section::ALL,
            [
                Section::Conversation,
                Section::Proxy,
                Section::Automation,
                Section::Plugins,
                Section::Settings,
            ]
        );
        assert_eq!(Section::Proxy.label(), "Proxy");
        assert_eq!(Section::Automation.label(), "Automação");
        assert_eq!(Section::Plugins.label(), "Plugins");
        assert_eq!(Section::Settings.label(), "Configurações");
    }

    #[test]
    fn global_panels_replace_the_conversation() {
        for section in Section::ALL {
            if section == Section::Conversation {
                continue;
            }
            assert!(section.is_global());
        }
    }

    #[test]
    fn navigation_labels_are_unique() {
        let mut labels: Vec<&str> = Section::ALL.iter().map(|section| section.label()).collect();
        labels.sort_unstable();
        let count = labels.len();
        labels.dedup();
        assert_eq!(labels.len(), count);
    }

    #[test]
    fn drag_target_width_uses_initial_anchor_without_drift() {
        let sidebar_drag = DragState {
            kind: DragKind::Sidebar,
            start_x: gpui::px(280.0),
            start_width: 280.0,
        };
        assert_eq!(drag_target_width(sidebar_drag, gpui::px(340.0)), 340.0);
        assert_eq!(drag_target_width(sidebar_drag, gpui::px(250.0)), 250.0);

        let rightbar_drag = DragState {
            kind: DragKind::Rightbar,
            start_x: gpui::px(900.0),
            start_width: 380.0,
        };
        // Arrastar para a esquerda aumenta o painel direito.
        assert_eq!(drag_target_width(rightbar_drag, gpui::px(820.0)), 460.0);
        // Arrastar para a direita diminui o painel direito.
        assert_eq!(drag_target_width(rightbar_drag, gpui::px(950.0)), 330.0);
    }

    #[test]
    fn estimate_tokens_handles_empty_and_utf8_text() {
        assert_eq!(estimate_tokens(""), 0);
        assert_eq!(estimate_tokens("a"), 1);
        assert_eq!(estimate_tokens("abcd"), 1);
        assert_eq!(estimate_tokens("abcde"), 2);
        assert_eq!(estimate_tokens("ação"), 1);
    }
}
