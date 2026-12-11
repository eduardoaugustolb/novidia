use crate::ui::composer::{has_pending_images, restore_pending_images, take_pending_images};
use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use gpui::prelude::*;
use gpui::{Context, FocusHandle, KeyDownEvent, Pixels, Point, ScrollHandle, Timer, Window, div};

use crate::api::{
    AccountAction, Approval, ApprovalDecisionInput, ApprovalMode, Benchmarks, Client, Deliverable,
    FileDiffEntry, HarnessTool, LogEntry, Logs, McpServer, ModelInfo, Orchestrator, PlannerState,
    ProjectItem, QuestionSet, Resources, Schedule, Skill, State, Telemetry, TurnDiff,
    UpdateSessionRequest, discover_origin,
};
use crate::backend::{BackendManager, BackendState};
use crate::host::{
    GlobalSseEvent, HostApproval, HostClient, HostEvent, HostMessage, HostSession, WorkspaceEntry,
    WorkspaceFile, WorkspaceMatch, approval_from_pending, discover_endpoint,
};
use crate::projects::{
    ProjectRegistry, detect_git_branch, format_workspace_path, normalize_workspace_path,
    pick_directory_dialog,
};
use crate::terminal::{TerminalCommand, TerminalHandle};
use crate::ui::layout::LayoutState;

/// Severidade de uma notificação (toast).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ToastKind {
    /// Mensagem neutra.
    Info,
    /// Confirmação de ação concluída com sucesso.
    Success,
    /// Falha que exige atenção do usuário.
    Error,
}

/// Classifica a mensagem de um toast pela natureza do texto (erros começam com verbos de falha).
fn classify_toast(message: &str) -> ToastKind {
    let error_prefixes = [
        "Falh",
        "O agente falhou",
        "Selecione",
        "Não foi possível",
        "Erro",
        "Nenhum",
        "Sem ",
    ];
    if error_prefixes
        .iter()
        .any(|prefix| message.starts_with(prefix))
    {
        ToastKind::Error
    } else {
        ToastKind::Success
    }
}

fn session_status_from_agent_event(kind: &str) -> Option<&'static str> {
    match kind {
        "agent.started" => Some("running"),
        "agent.done" | "agent.finished" | "session.cancelled" => Some("idle"),
        "agent.error" => Some("failed"),
        _ => None,
    }
}

fn set_session_status(sessions: &mut [HostSession], id: &str, status: &str) {
    if let Some(session) = sessions.iter_mut().find(|session| session.id == id) {
        session.status = status.to_string();
    }
}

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
            Section::Proxy => "Backend",
            Section::Automation => "Automação",
            Section::Plugins => "Plugins",
            Section::Settings => "Configurações",
        }
    }

    pub fn note(self) -> &'static str {
        match self {
            Section::Conversation => "Conversa da sessão ativa com o agente.",
            Section::Proxy => "Atividade, telemetria, recursos, orquestrador e modelos do backend.",
            Section::Automation => "Tarefas agendadas pelo harness e suas próximas execuções.",
            Section::Plugins => "Plugins e extensões registrados no harness.",
            Section::Settings => "Tema, modelos e conexão com o backend.",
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

/// Deriva um título curto e legível para a sessão a partir da primeira mensagem do usuário.
pub fn derive_session_title(text: &str) -> String {
    let first_line = text
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or_default();
    let cleaned = first_line
        .trim_start_matches(['#', '*', '-', '>', '`', ' '])
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    if cleaned.is_empty() {
        return "Nova sessão".to_string();
    }
    const MAX_CHARS: usize = 42;
    if cleaned.chars().count() <= MAX_CHARS {
        return cleaned;
    }
    let mut prefix: String = cleaned.chars().take(MAX_CHARS).collect();
    if let Some(last_space) = prefix.rfind(' ')
        && last_space >= 12
    {
        prefix.truncate(last_space);
    }
    format!("{}…", prefix.trim_end())
}

fn copy_dir_recursive(src: &std::path::Path, dst: &std::path::Path) -> Result<(), String> {
    std::fs::create_dir_all(dst).map_err(|err| err.to_string())?;
    let entries = std::fs::read_dir(src).map_err(|err| err.to_string())?;
    for entry in entries {
        let entry = entry.map_err(|err| err.to_string())?;
        let path = entry.path();
        let target = dst.join(entry.file_name());
        if path.is_dir() {
            copy_dir_recursive(&path, &target)?;
        } else {
            std::fs::copy(&path, &target).map_err(|err| err.to_string())?;
        }
    }
    Ok(())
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
    pub desktop_update: Option<crate::updater::UpdateStatus>,
    pub desktop_update_applying: bool,
    pub desktop_update_message: Option<String>,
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
    /// Posição atual do cursor `(row, col)` do terminal.
    pub terminal_cursor: (usize, usize),
    /// Indica se o cursor do terminal está visível.
    pub terminal_cursor_visible: bool,
    /// Indica se o processo do terminal ainda está em execução.
    pub terminal_running: bool,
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
    /// Indica que o toast está executando animação de saída.
    pub toast_closing: bool,
    /// Severidade do toast em exibição.
    pub toast_kind: ToastKind,
    /// Fila curta de toasts aguardando exibição (máx. 3).
    pub toast_queue: VecDeque<(String, ToastKind)>,
    /// Indica se o popover de seleção de modelo do compositor está aberto.
    pub model_picker_open: bool,
    /// Indica se o diálogo de referência rápida de atalhos está aberto.
    pub shortcuts_open: bool,
    /// Indica que o diálogo de atalhos está executando animação de saída.
    pub shortcuts_closing: bool,
    /// Texto de busca no diálogo de atalhos.
    pub shortcuts_search: String,
    /// Handle de foco da busca no diálogo de atalhos.
    pub shortcuts_search_focus: FocusHandle,
    /// Registro persistente de projetos (`~/.novidia/projects.json`).
    pub projects: ProjectRegistry,
    /// Indica se o diálogo de seleção de projetos está aberto.
    pub projects_open: bool,
    /// Indica que o diálogo de projetos está executando animação de saída.
    pub projects_closing: bool,
    /// Caminho digitado no modal de projetos.
    pub projects_path_input: String,
    /// Handle de foco do input de caminho do modal de projetos.
    pub projects_input_focus: FocusHandle,
    /// Erro de validação exibido no modal de projetos.
    pub projects_error: Option<String>,
    /// Indica se o assistente inicial (onboarding) está aberto.
    pub onboarding_open: bool,
    /// Indica que o onboarding está executando animação de saída.
    pub onboarding_closing: bool,
    /// Etapa atual do onboarding (0..=3).
    pub onboarding_step: usize,
    /// Caminho digitado no passo de projeto do onboarding.
    pub onboarding_project_input: String,
    /// Handle de foco do input de projeto no onboarding.
    pub onboarding_project_focus: FocusHandle,
    /// Erro de validação exibido no onboarding.
    pub onboarding_error: Option<String>,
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
    /// Formulário de criação de tarefa agendada aberto.
    pub schedule_form_open: bool,
    /// Prompt da nova tarefa agendada.
    pub schedule_prompt_input: String,
    /// Foco do prompt da nova tarefa agendada.
    pub schedule_prompt_focus: FocusHandle,
    /// Tipo de regra da nova tarefa (`every`, `after`, `at`, `cron`).
    pub schedule_rule_kind: String,
    /// Valor da regra (minutos, HH:MM ou expressão cron).
    pub schedule_rule_value: String,
    /// Foco do valor da regra.
    pub schedule_rule_focus: FocusHandle,
    /// Erro de validação do formulário de agendamento.
    pub schedule_form_error: Option<String>,
    /// Formulário de instalação/criação de skill aberto.
    pub skill_form_open: bool,
    /// Nome da nova skill.
    pub skill_name_input: String,
    /// Foco do nome da skill.
    pub skill_name_focus: FocusHandle,
    /// Descrição da nova skill.
    pub skill_desc_input: String,
    /// Foco da descrição da skill.
    pub skill_desc_focus: FocusHandle,
    /// Instruções (Markdown) da nova skill.
    pub skill_body_input: String,
    /// Foco do corpo da skill.
    pub skill_body_focus: FocusHandle,
    /// `true` para instalar no projeto ativo (`.dsh/skills`), `false` para global (`~/.dsh/skills`).
    pub skill_scope_project: bool,
    /// Erro de validação/instalação de skill.
    pub skill_form_error: Option<String>,
    /// Modo global de aprovação de ferramentas (`normal`, `accept_edits`, `yolo`).
    pub approval_mode: ApprovalMode,
    /// Indica se o seletor de modo de aprovação está aberto.
    pub mode_picker_open: bool,
    /// Guarda temporal para evitar que clicar no gatilho feche e reabra um popover.
    pub popover_guard: Option<Instant>,
    /// Handle de rolagem do compositor.
    pub composer_scroll: ScrollHandle,
    /// Handle de rolagem do transcript da conversa.
    pub chat_scroll: ScrollHandle,
    /// Indica se o transcript deve acompanhar automaticamente o final durante streaming.
    pub chat_following: bool,
    /// Handle de rolagem da tela do terminal.
    pub terminal_scroll: ScrollHandle,
    /// Últimas dimensões conhecidas do terminal `(rows, cols)`.
    pub terminal_size: (u16, u16),
    /// Grupos de ferramentas expandidos por chave.
    pub expanded_tool_groups: HashSet<String>,
    /// Chamadas individuais de ferramentas expandidas por chave.
    pub expanded_tools: HashSet<String>,
    /// Cards de aprovação exibindo JSON bruto por ID.
    pub show_raw_approval_json: HashSet<String>,
    /// Diffs por turno indexados pelo ID da sessão.
    pub turn_diffs: HashMap<String, Vec<TurnDiff>>,
    /// Chamadas de ferramentas preservadas de turnos já concluídos, por `(session_id, message_idx)`.
    pub completed_turn_tools: HashMap<(String, usize), Vec<HostEvent>>,
    /// Pastas de projeto expandidas na sidebar.
    pub expanded_projects: HashSet<String>,
    /// Branch git atual por projeto (chaveado por ID ou caminho normalizado).
    pub project_branches: HashMap<String, String>,
    /// Indica se o stream SSE global está conectado.
    pub sse_connected: bool,
    /// Geração para reiniciar o stream SSE global quando o endpoint muda.
    pub sse_generation: Arc<AtomicU64>,
    /// Identificador da assinatura atual de wakeup do terminal.
    pub terminal_wake_gen: u64,
    /// Pilha de histórico para navegação voltar/avançar.
    pub nav_back: Vec<(Section, Option<String>)>,
    /// Pilha de avanço para navegação voltar/avançar.
    pub nav_forward: Vec<(Section, Option<String>)>,
    /// Sessão atualmente em renomeação inline na sidebar.
    pub renaming_session_id: Option<String>,
    /// Texto digitado na renomeação inline da sessão.
    pub rename_session_input: String,
    /// Handle de foco do input de renomeação inline.
    pub rename_session_focus: FocusHandle,
    /// Tooltip de ícone em exibição: (id do gatilho, texto, posição da tela).
    pub tooltip: Option<(gpui::SharedString, &'static str, Option<Point<Pixels>>)>,
    pub tooltip_task: Option<gpui::Task<()>>,
    /// Menu de contexto da sidebar aberto: (session_id, posição da tela).
    pub sidebar_menu: Option<(String, Point<Pixels>)>,
    /// Preferência de movimento reduzido: desativa animações em loop e
    /// transições decorativas (indicadores e menus aparecem estáticos).
    pub reduced_motion: bool,
    /// Dia selecionado no heatmap de atividade (`YYYY-MM-DD`).
    pub selected_heatmap_day: Option<String>,
    /// Métrica do heatmap (`false` = Gerações, `true` = Tokens).
    pub heatmap_metric_tokens: bool,
    /// Exibe revisão de diffs na aba Arquivos da rightbar.
    pub show_diffs_in_files: bool,
}

impl Playground {
    pub fn new(cx: &mut Context<Self>) -> Self {
        Self::new_with_backend(Arc::new(BackendManager::from_env()), cx)
    }

    pub fn new_with_backend(backend: Arc<BackendManager>, cx: &mut Context<Self>) -> Self {
        let origin = discover_origin();
        let initial_endpoint = discover_endpoint();
        let layout = LayoutState::load().unwrap_or_default();
        let projects = ProjectRegistry::load_default();
        let onboarding_open = !layout.onboarding_completed;
        let onboarding_project_input = projects.active_workspace().display().to_string();
        let mut expanded_projects = HashSet::new();
        if let Some(id) = projects.active_project_id.clone() {
            expanded_projects.insert(id);
        }
        expanded_projects.insert(onboarding_project_input.clone());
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
            terminal_cursor: (0, 0),
            terminal_cursor_visible: true,
            terminal_running: false,
            terminal_draft: String::new(),
            terminal_focus: cx.focus_handle(),
            draft: String::new(),
            focus: cx.focus_handle(),
            sending: false,
            selected_model: None,
            layout,
            drag: None,
            rightbar_tab: RightbarTab::Files,
            sidebar_search: String::new(),
            sidebar_search_focus: cx.focus_handle(),
            toast_id: 0,
            toast_closing: false,
            toast_kind: ToastKind::Info,
            toast_queue: VecDeque::new(),
            model_picker_open: false,
            shortcuts_open: false,
            shortcuts_closing: false,
            shortcuts_search: String::new(),
            shortcuts_search_focus: cx.focus_handle(),
            projects,
            projects_open: false,
            projects_closing: false,
            projects_path_input: String::new(),
            projects_input_focus: cx.focus_handle(),
            projects_error: None,
            onboarding_open,
            onboarding_closing: false,
            onboarding_step: 0,
            onboarding_project_input,
            onboarding_project_focus: cx.focus_handle(),
            onboarding_error: None,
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
            schedule_form_open: false,
            schedule_prompt_input: String::new(),
            schedule_prompt_focus: cx.focus_handle(),
            schedule_rule_kind: "every".to_string(),
            schedule_rule_value: "30".to_string(),
            schedule_rule_focus: cx.focus_handle(),
            schedule_form_error: None,
            skill_form_open: false,
            skill_name_input: String::new(),
            skill_name_focus: cx.focus_handle(),
            skill_desc_input: String::new(),
            skill_desc_focus: cx.focus_handle(),
            skill_body_input: String::new(),
            skill_body_focus: cx.focus_handle(),
            skill_scope_project: true,
            skill_form_error: None,
            approval_mode: ApprovalMode::Normal,
            mode_picker_open: false,
            popover_guard: None,
            desktop_update: None,
            desktop_update_applying: false,
            desktop_update_message: None,
            composer_scroll: ScrollHandle::new(),
            chat_scroll: ScrollHandle::new(),
            chat_following: true,
            terminal_scroll: ScrollHandle::new(),
            terminal_size: (40, 160),
            expanded_tool_groups: HashSet::new(),
            expanded_tools: HashSet::new(),
            show_raw_approval_json: HashSet::new(),
            turn_diffs: HashMap::new(),
            completed_turn_tools: HashMap::new(),
            expanded_projects,
            project_branches: HashMap::new(),
            sse_connected: false,
            sse_generation: Arc::new(AtomicU64::new(1)),
            terminal_wake_gen: 0,
            nav_back: Vec::new(),
            nav_forward: Vec::new(),
            renaming_session_id: None,
            rename_session_input: String::new(),
            rename_session_focus: cx.focus_handle(),
            tooltip: None,
            tooltip_task: None,
            sidebar_menu: None,
            reduced_motion: false,
            selected_heatmap_day: None,
            heatmap_metric_tokens: false,
            show_diffs_in_files: false,
        };
        // Restaura o tema persistido junto do layout antes do primeiro frame.
        crate::theme::set_mode(crate::theme::ThemeMode::from_index(
            playground.layout.theme_mode,
        ));
        playground.start_backend_supervisor(cx);
        playground.check_for_updates(cx);
        playground.start_global_sse(cx);
        playground.start_fallback_refresh(cx);
        playground.refresh_project_branches(cx);
        playground
    }

    /// Conecta a um host existente ou inicia um processo isolado gerenciado,
    /// monitorando sua saúde e reconectando automaticamente com backoff.
    fn start_backend_supervisor(&mut self, cx: &mut Context<Self>) {
        let backend = Arc::clone(&self.backend);
        let host_client = self.host.clone();
        let harness_api = self.harness_api.clone();
        let proxy_client = self.client.clone();
        let sse_generation = Arc::clone(&self.sse_generation);

        cx.spawn(async move |this, cx| {
            let mut attempt: u32 = 0;
            loop {
                let is_connected = this
                    .read_with(cx, |app: &Playground, _| app.backend_state.is_connected())
                    .unwrap_or(false);
                if is_connected {
                    let backend_check = Arc::clone(&backend);
                    let host_check = host_client.clone();
                    let _ = &backend_check;
                    let alive = cx
                        .background_executor()
                        .spawn(async move { host_check.health().is_ok() })
                        .await;
                    if alive {
                        Timer::after(Duration::from_secs(5)).await;
                        continue;
                    }
                    attempt = 1;
                    let _ = this.update(cx, |app, cx| {
                        app.host_online = false;
                        app.sse_connected = false;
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
                        // Evita um laço quente quando a sondagem de saúde logo após
                        // reconectar ainda falha (ex.: host antigo sem `/api/health`).
                        let recovered = attempt > 0;
                        attempt = 0;
                        let unified = backend.unified_origin();
                        host_client.update_endpoint(endpoint.clone());
                        harness_api.update_endpoint(endpoint.base.clone(), endpoint.token.clone());
                        if let Some(ref origin) = unified {
                            proxy_client.update_endpoint(origin.clone(), None);
                        }
                        sse_generation.fetch_add(1, Ordering::Relaxed);
                        let _ = this.update(cx, |app, cx| {
                            if let Some(origin) = unified {
                                app.origin = origin;
                            }
                            app.host_online = true;
                            app.backend_state = BackendState::Connected {
                                endpoint,
                                ownership,
                                identity,
                            };
                            if !app.workspace_files_loaded {
                                app.load_workspace_dir(None, cx);
                            }
                            app.sync_projects_with_backend(cx);
                            app.fetch_initial_snapshots(cx);
                            cx.notify();
                        });
                        if recovered {
                            Timer::after(Duration::from_millis(750)).await;
                        }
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
        let proxy_client = self.client.clone();
        let sse_generation = Arc::clone(&self.sse_generation);
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { backend.restart() })
                .await;
            let unified = this
                .read_with(cx, |app: &Playground, _| app.backend.unified_origin())
                .ok()
                .flatten();
            let _ = this.update(cx, |app, cx| {
                match result {
                    Ok((endpoint, ownership, identity)) => {
                        host_client.update_endpoint(endpoint.clone());
                        harness_api.update_endpoint(endpoint.base.clone(), endpoint.token.clone());
                        if let Some(origin) = unified {
                            proxy_client.update_endpoint(origin.clone(), None);
                            app.origin = origin;
                        }
                        sse_generation.fetch_add(1, Ordering::Relaxed);
                        app.host_online = true;
                        app.backend_state = BackendState::Connected {
                            endpoint,
                            ownership,
                            identity,
                        };
                        app.sync_projects_with_backend(cx);
                        app.fetch_initial_snapshots(cx);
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

    /// Nome curto do projeto ativo (ou do diretório atual).
    pub fn active_project_name(&self) -> String {
        if let Some(proj) = self.projects.active_project() {
            return proj.name.clone();
        }
        let ws = self.backend.workspace();
        ws.file_name()
            .and_then(|n| n.to_str())
            .filter(|n| !n.trim().is_empty())
            .map(str::to_owned)
            .unwrap_or_else(|| format_workspace_path(&ws))
    }

    /// Caminho formatado do workdir ativo para exibição na UI.
    pub fn active_workspace_display(&self) -> String {
        format_workspace_path(&self.backend.workspace())
    }

    /// Branch git atual do projeto ativo, se detectado.
    pub fn active_project_branch(&self) -> Option<String> {
        if let Some(proj) = self.projects.active_project() {
            if let Some(branch) = self.project_branches.get(&proj.id) {
                return Some(branch.clone());
            }
            let path_key = proj.path.display().to_string();
            if let Some(branch) = self.project_branches.get(&path_key) {
                return Some(branch.clone());
            }
        }
        let ws_key = self.backend.workspace().display().to_string();
        self.project_branches.get(&ws_key).cloned()
    }

    /// Navega para uma seção registrando o estado anterior no histórico voltar/avançar.
    pub fn navigate_section(&mut self, section: Section, cx: &mut Context<Self>) {
        if self.section != section {
            self.nav_back
                .push((self.section, self.active_session.clone()));
            if self.nav_back.len() > 32 {
                self.nav_back.remove(0);
            }
            self.nav_forward.clear();
            self.section = section;
        }
        self.layout.narrow_expanded = false;
        cx.notify();
    }

    pub fn can_go_back(&self) -> bool {
        !self.nav_back.is_empty()
    }

    pub fn can_go_forward(&self) -> bool {
        !self.nav_forward.is_empty()
    }

    pub fn go_back(&mut self, cx: &mut Context<Self>) {
        let Some((prev_section, prev_session)) = self.nav_back.pop() else {
            return;
        };
        self.nav_forward
            .push((self.section, self.active_session.clone()));
        self.restore_nav_target(prev_section, prev_session, cx);
    }

    pub fn go_forward(&mut self, cx: &mut Context<Self>) {
        let Some((next_section, next_session)) = self.nav_forward.pop() else {
            return;
        };
        self.nav_back
            .push((self.section, self.active_session.clone()));
        self.restore_nav_target(next_section, next_session, cx);
    }

    fn restore_nav_target(
        &mut self,
        section: Section,
        session: Option<String>,
        cx: &mut Context<Self>,
    ) {
        self.section = section;
        if let Some(sid) = session
            && self.sessions.iter().any(|s| s.id == sid)
        {
            self.select_session_without_history(sid, cx);
            return;
        }
        cx.notify();
    }

    /// Abre o modal de seleção/gerenciamento de projetos.
    pub fn open_projects_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.projects = ProjectRegistry::load_default();
        self.projects_open = true;
        self.projects_error = None;
        self.projects_path_input.clear();
        self.projects_input_focus.focus(window);
        cx.notify();
    }

    /// Abre o seletor gráfico de diretório do sistema (zenity/kdialog) em background.
    pub fn browse_project_directory(&mut self, cx: &mut Context<Self>) {
        let initial = Some(self.backend.workspace());
        cx.spawn(async move |this, cx| {
            let picked = cx
                .background_executor()
                .spawn(async move { pick_directory_dialog(initial.as_deref()) })
                .await;
            let _ = this.update(cx, |app, cx| {
                match picked {
                    Ok(Some(path)) => app.switch_project(path, cx),
                    Ok(None) => {}
                    Err(err) => {
                        app.projects_error = Some(err);
                        cx.notify();
                    }
                }
            });
        })
        .detach();
    }

    /// Remove um projeto do registro persistido e do backend unificado.
    pub fn remove_project(&mut self, id: &str, cx: &mut Context<Self>) {
        let id_owned = id.to_string();
        self.projects.remove(id);
        self.expanded_projects.remove(id);
        self.project_branches.remove(id);
        if let Err(err) = self.projects.save_default() {
            self.projects_error = Some(err);
        }
        if self.backend.unified_origin().is_some() {
            let client = self.client.clone();
            cx.background_executor()
                .spawn(async move {
                    let _ = client.delete_project(&id_owned);
                })
                .detach();
        }
        cx.notify();
    }

    /// Expande ou recolhe uma pasta de projeto na sidebar.
    pub fn toggle_project_expanded(&mut self, key: String, cx: &mut Context<Self>) {
        if !self.expanded_projects.remove(&key) {
            self.expanded_projects.insert(key);
        }
        cx.notify();
    }

    /// Retorna as sessões associadas a um workspace específico (por caminho normalizado).
    pub fn sessions_for_workspace(&self, workspace: &std::path::Path) -> Vec<&HostSession> {
        let target = normalize_workspace_path(&workspace.to_string_lossy());
        self.sessions
            .iter()
            .filter(|s| {
                s.workspace
                    .as_deref()
                    .is_some_and(|w| normalize_workspace_path(w) == target)
            })
            .collect()
    }

    /// Sincroniza projetos locais (`~/.novidia/projects.json`) com `/api/projects`.
    pub fn sync_projects_with_backend(&mut self, cx: &mut Context<Self>) {
        if self.backend.unified_origin().is_none() {
            self.refresh_project_branches(cx);
            return;
        }
        let client = self.client.clone();
        let local_entries = self.projects.projects.clone();
        cx.spawn(async move |this, cx| {
            let synced = cx
                .background_executor()
                .spawn(async move {
                    let mut remote = client.projects().ok()?;
                    let remote_paths: HashSet<_> = remote
                        .iter()
                        .map(|p| normalize_workspace_path(&p.path))
                        .collect();
                    let mut mutated = false;
                    for local in local_entries {
                        let norm = normalize_workspace_path(&local.path.to_string_lossy());
                        if !remote_paths.contains(&norm)
                            && local.path.is_dir()
                            && client
                                .upsert_project(
                                    Some(&local.name),
                                    &local.path.to_string_lossy(),
                                )
                                .is_ok()
                        {
                            mutated = true;
                        }
                    }
                    if mutated
                        && let Ok(updated) = client.projects()
                    {
                        remote = updated;
                    }
                    Some(remote)
                })
                .await;

            if let Some(remote) = synced {
                let _ = this.update(cx, |app, cx| {
                    app.projects.sync_from_remote(&remote);
                    let _ = app.projects.save_default();
                    if let Some(active) = app.projects.active_project() {
                        app.expanded_projects.insert(active.id.clone());
                        app.expanded_projects
                            .insert(active.path.display().to_string());
                    }
                    app.refresh_project_branches(cx);
                    cx.notify();
                });
            }
        })
        .detach();
    }

    /// Atualiza o branch git atual de cada projeto cadastrado em background.
    pub fn refresh_project_branches(&mut self, cx: &mut Context<Self>) {
        let targets: Vec<(String, std::path::PathBuf)> = self
            .projects
            .projects
            .iter()
            .map(|p| (p.id.clone(), p.path.clone()))
            .collect();
        if targets.is_empty() {
            return;
        }
        cx.spawn(async move |this, cx| {
            let results = cx
                .background_executor()
                .spawn(async move {
                    targets
                        .into_iter()
                        .map(|(id, path)| {
                            let branch = detect_git_branch(&path);
                            (id, path, branch)
                        })
                        .collect::<Vec<_>>()
                })
                .await;
            let _ = this.update(cx, |app, cx| {
                for (id, path, branch) in results {
                    let path_key = path.display().to_string();
                    match branch {
                        Some(b) => {
                            app.project_branches.insert(id, b.clone());
                            app.project_branches.insert(path_key, b);
                        }
                        None => {
                            app.project_branches.remove(&id);
                            app.project_branches.remove(&path_key);
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Verifica em background se há nova release do app desktop no GitHub.
    pub fn check_for_updates(&mut self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    crate::updater::check_desktop_update(crate::updater::DEFAULT_GITHUB_REPO)
                })
                .await;
            let _ = this.update(cx, |app, cx| {
                if let Ok(status) = result {
                    app.desktop_update = Some(status);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Baixa, valida SHA-256 e substitui o AppImage atual em background.
    pub fn apply_desktop_update(&mut self, cx: &mut Context<Self>) {
        let Some(status) = self.desktop_update.clone() else {
            self.notify_toast("Nenhuma atualização carregada.".to_string(), cx);
            return;
        };
        if self.desktop_update_applying {
            return;
        }
        self.desktop_update_applying = true;
        self.desktop_update_message = Some(format!("Baixando v{}...", status.latest));
        cx.notify();

        let target_version = status.latest.clone();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { crate::updater::apply_desktop_update(&status) })
                .await;
            let _ = this.update(cx, |app, cx| {
                app.desktop_update_applying = false;
                match result {
                    Ok(()) => {
                        let msg = format!("Atualizado para v{target_version} — reinicie o app");
                        app.desktop_update_message = Some(msg.clone());
                        app.notify_toast(msg, cx);
                    }
                    Err(err) => {
                        app.desktop_update_message = Some(err.clone());
                        app.notify_toast(err, cx);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Seleciona/cadastra um projeto, persiste em `projects.json` e atualiza o backend/terminal no novo `workdir`.
    pub fn switch_project(&mut self, path: std::path::PathBuf, cx: &mut Context<Self>) {
        let entry = match self.projects.select_or_add(&path) {
            Ok(entry) => entry,
            Err(err) => {
                self.projects_error = Some(err);
                cx.notify();
                return;
            }
        };
        if let Err(err) = self.projects.save_default() {
            self.projects_error = Some(err);
            cx.notify();
            return;
        }

        self.projects_open = false;
        self.projects_error = None;
        self.projects_path_input.clear();
        self.expanded_projects.insert(entry.id.clone());
        self.expanded_projects
            .insert(entry.path.display().to_string());
        self.workspace_files.clear();
        self.workspace_files_loaded = false;
        self.workspace_files_error = None;
        self.workspace_expanded_dirs.clear();
        self.workspace_dir_children.clear();
        self.workspace_preview = None;
        self.workspace_preview_error = None;
        self.workspace_search.clear();
        self.workspace_search_results = None;

        self.refresh_project_branches(cx);

        if self.backend.unified_origin().is_some() {
            let client = self.client.clone();
            let name = entry.name.clone();
            let path_str = entry.path.to_string_lossy().to_string();
            cx.background_executor()
                .spawn(async move {
                    let _ = client.upsert_project(Some(&name), &path_str);
                })
                .detach();
        }

        let already_connected = matches!(self.backend_state, BackendState::Connected { .. });
        if !already_connected && self.backend.unified_origin().is_none() {
            self.backend_state = BackendState::Starting;
        }
        cx.notify();

        let backend = Arc::clone(&self.backend);
        let host_client = self.host.clone();
        let harness_api = self.harness_api.clone();
        let new_ws = entry.path.clone();
        let proj_name = entry.name.clone();
        cx.spawn(async move |this, cx| {
            if already_connected {
                let reg_host = host_client.clone();
                let reg_ws = new_ws.clone();
                let reg_result = cx
                    .background_executor()
                    .spawn(async move { reg_host.register_workspace(&reg_ws) })
                    .await;
                let _ = this.update(cx, |app, cx| {
                    match reg_result {
                        Ok(_) => {
                            app.load_workspace_dir(None, cx);
                            app.notify_toast(format!("Projeto ativo: {proj_name}"), cx);
                        }
                        Err(error) => {
                            app.notify_toast(format!("Falha ao registrar projeto: {error}"), cx);
                        }
                    }
                    cx.notify();
                });
                return;
            }

            let result = cx
                .background_executor()
                .spawn(async move { backend.switch_workspace(new_ws) })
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
                        app.load_workspace_dir(None, cx);
                        app.notify_toast(format!("Projeto ativo: {proj_name}"), cx);
                    }
                    Err(error) => {
                        app.host_online = false;
                        app.backend_state = BackendState::Failed {
                            error: error.clone(),
                        };
                        app.notify_toast(format!("Falha ao abrir projeto: {error}"), cx);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Escuta o stream SSE global (`/api/events` ou `/events`) com reconexão via `Last-Event-ID`,
    /// acordando a UI GPUI imediatamente sem polling de 2 segundos.
    fn start_global_sse(&mut self, cx: &mut Context<Self>) {
        enum SseSignal {
            Connected,
            Event(GlobalSseEvent),
            Disconnected,
        }

        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<SseSignal>();
        let backend = Arc::clone(&self.backend);
        let harness_api = self.harness_api.clone();
        let proxy_client = self.client.clone();
        let sse_generation = Arc::clone(&self.sse_generation);

        std::thread::spawn(move || {
            let mut last_id: Option<String> = None;
            let mut last_gen = sse_generation.load(Ordering::Relaxed);
            let mut backoff_ms: u64 = 300;
            loop {
                let current_gen = sse_generation.load(Ordering::Relaxed);
                if current_gen != last_gen {
                    last_gen = current_gen;
                    last_id = None;
                    backoff_ms = 300;
                }

                let unified = backend.unified_origin();
                let after_id = last_id.clone();
                let res = if let Some(origin) = unified {
                    let client = Client::new(origin);
                    client.stream_events_with_open(
                        "/api/events",
                        after_id.as_deref(),
                        || {
                            let _ = tx.send(SseSignal::Connected);
                        },
                        |ev| {
                            if !ev.id.is_empty() {
                                last_id = Some(ev.id.clone());
                            }
                            let _ = tx.send(SseSignal::Event(ev));
                        },
                    )
                } else {
                    // Fallback: tenta `/events` diretamente no host local (anexado ou gerenciado) ou `/api/events` no proxy.
                    let host_base = harness_api.base();
                    if !host_base.is_empty() {
                        harness_api.stream_events_with_open(
                            "/events",
                            after_id.as_deref(),
                            || {
                                let _ = tx.send(SseSignal::Connected);
                            },
                            |ev| {
                                if !ev.id.is_empty() {
                                    last_id = Some(ev.id.clone());
                                }
                                let _ = tx.send(SseSignal::Event(ev));
                            },
                        )
                    } else {
                        proxy_client.stream_events_with_open(
                            "/api/events",
                            after_id.as_deref(),
                            || {
                                let _ = tx.send(SseSignal::Connected);
                            },
                            |ev| {
                                if !ev.id.is_empty() {
                                    last_id = Some(ev.id.clone());
                                }
                                let _ = tx.send(SseSignal::Event(ev));
                            },
                        )
                    }
                };

                let _ = tx.send(SseSignal::Disconnected);
                if res.is_ok() {
                    backoff_ms = 300;
                } else {
                    backoff_ms = (backoff_ms * 2).min(15_000);
                }

                // Dorme em fatias curtas para reagir rápido se o backend trocar de geração.
                let mut waited = 0u64;
                while waited < backoff_ms {
                    if sse_generation.load(Ordering::Relaxed) != last_gen {
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(100));
                    waited += 100;
                }
            }
        });

        cx.spawn(async move |this, cx| {
            while let Some(first) = rx.recv().await {
                let mut batch = vec![first];
                while let Ok(more) = rx.try_recv() {
                    batch.push(more);
                }
                let ok = this
                    .update(cx, |app, cx| {
                        let mut reconnected = false;
                        for sig in batch {
                            match sig {
                                SseSignal::Connected => {
                                    app.sse_connected = true;
                                    reconnected = true;
                                }
                                SseSignal::Disconnected => {
                                    app.sse_connected = false;
                                }
                                SseSignal::Event(event) => {
                                    app.sse_connected = true;
                                    app.handle_global_sse_event(event, cx);
                                }
                            }
                        }
                        if reconnected {
                            app.fetch_initial_snapshots(cx);
                        }
                        cx.notify();
                    })
                    .is_ok();
                if !ok {
                    break;
                }
            }
        })
        .detach();
    }

    /// Fallback suave de saúde a cada 10s apenas quando o SSE global está desconectado
    /// ou algum subsistema ainda não concluiu o handshake inicial.
    fn start_fallback_refresh(&mut self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            loop {
                Timer::after(Duration::from_secs(10)).await;
                let should_refresh = this
                    .read_with(cx, |app: &Playground, _| {
                        !app.sse_connected || !app.online || !app.host_online
                    })
                    .unwrap_or(false);
                if should_refresh {
                    let _ = this.update(cx, |app, cx| {
                        app.fetch_initial_snapshots(cx);
                    });
                }
            }
        })
        .detach();
    }

    /// Busca todos os snapshots iniciais em paralelo sem bloquear em `proxy_offline_ticks == 0`.
    pub fn fetch_initial_snapshots(&mut self, cx: &mut Context<Self>) {
        let proxy_client = self.client.clone();
        let host_client = self.host.clone();
        let harness_api = self.harness_api.clone();
        let host_ready = self.backend_state.is_connected();
        let active_session = self.active_session.clone();
        let catalog_root = self.projects.active_workspace().to_string_lossy().into_owned();

        cx.spawn(async move |this, cx| {
            let state_task = {
                let c = proxy_client.clone();
                cx.background_executor().spawn(async move { c.state() })
            };
            let resources_task = {
                let c = proxy_client.clone();
                cx.background_executor().spawn(async move { c.resources() })
            };
            let telemetry_task = {
                let c = proxy_client.clone();
                cx.background_executor().spawn(async move { c.telemetry() })
            };
            let orchestrator_task = {
                let c = proxy_client.clone();
                cx.background_executor()
                    .spawn(async move { c.orchestrator() })
            };
            let benchmarks_task = {
                let c = proxy_client.clone();
                cx.background_executor()
                    .spawn(async move { c.benchmarks() })
            };
            let logs_task = {
                let c = proxy_client.clone();
                cx.background_executor().spawn(async move { c.logs() })
            };
            let models_task = {
                let c = proxy_client.clone();
                cx.background_executor().spawn(async move { c.models() })
            };

            let host_task = if host_ready {
                let hc = host_client.clone();
                let ha = harness_api.clone();
                Some(cx.background_executor().spawn(async move {
                    let sessions = hc.sessions();
                    let detail = active_session
                        .as_deref()
                        .and_then(|s| hc.session_detail(s).ok());
                    let diffs = active_session
                        .as_deref()
                        .and_then(|s| hc.session_diffs(s).ok());
                    let host_models = hc.models().ok();
                    let approval_mode = hc.approval_mode().ok();
                    let approvals = ha.approvals();
                    let questions = ha.questions();
                    let schedules = ha.schedules();
                    let deliverables = ha.deliverables();
                    let planner = ha.planner_state();
                    let skills = ha.skills(Some(&catalog_root));
                    let servers = ha.mcp_servers(&catalog_root);
                    let tools = ha.tools();
                    (
                        sessions,
                        detail,
                        diffs,
                        host_models,
                        approval_mode,
                        approvals,
                        questions,
                        schedules,
                        deliverables,
                        planner,
                        skills,
                        servers,
                        tools,
                    )
                }))
            } else {
                None
            };

            let state = state_task.await;
            let resources = resources_task.await;
            let telemetry = telemetry_task.await;
            let orchestrator = orchestrator_task.await;
            let benchmarks = benchmarks_task.await;
            let logs = logs_task.await;
            let models = models_task.await;
            let host = match host_task {
                Some(t) => Some(t.await),
                None => None,
            };

            let _ = this.update(cx, |app, cx| {
                let models_ok = models.is_ok();
                app.online = state.is_ok() || models_ok;
                if let Ok(state) = state {
                    app.state = Some(state);
                }
                if let Ok(resources) = resources {
                    app.resources = Some(resources);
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

                if let Some((
                    sessions,
                    detail,
                    diffs,
                    host_models,
                    approval_mode,
                    approvals,
                    questions,
                    schedules,
                    deliverables,
                    planner,
                    skills,
                    servers,
                    tools,
                )) = host
                {
                    app.host_online = sessions.is_ok();
                    if app.models.is_empty()
                        && let Some(list) = host_models
                        && !list.is_empty()
                    {
                        app.models = list
                            .into_iter()
                            .map(|m| crate::api::ModelInfo {
                                id: m.id,
                                context_length: m.context_length.map(i64::from),
                            })
                            .collect();
                    }
                    if app.host_online && !app.workspace_files_loaded {
                        app.load_workspace_dir(None, cx);
                    }
                    if let Ok(sessions) = sessions {
                        app.sessions = sessions;
                    }
                    if let Some(mode) = approval_mode {
                        app.approval_mode = mode;
                    }
                    if let Some(detail) = detail
                        && app.active_session.as_deref() == Some(detail.summary.id.as_str())
                    {
                        app.pending_approval = detail.pending_approval.map(approval_from_pending);
                        if !app.sending {
                            app.messages = detail
                                .messages
                                .into_iter()
                                .map(|m| HostMessage {
                                    id: m.id,
                                    role: m.role,
                                    text: m.text,
                                    created_at: m.created_at,
                                    blocks: m.blocks,
                                })
                                .collect();
                        }
                    }
                    if let Some(diffs) = diffs {
                        app.apply_session_diffs_response(diffs);
                    }
                    match approvals {
                        Ok(catalog) => {
                            app.approvals = Some(catalog.approvals);
                            app.approvals_error = None;
                        }
                        Err(error) => app.approvals_error = Some(error),
                    }
                    match questions {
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
                    match schedules {
                        Ok(catalog) => {
                            app.schedules = Some(catalog.schedules);
                            app.schedules_error = None;
                        }
                        Err(error) => app.schedules_error = Some(error),
                    }
                    match deliverables {
                        Ok(catalog) => {
                            app.deliverables = Some(catalog.deliverables);
                            app.deliverables_error = None;
                        }
                        Err(error) => app.deliverables_error = Some(error),
                    }
                    match planner {
                        Ok(snapshot) => {
                            app.plan_state = Some(snapshot);
                            app.plan_error = None;
                        }
                        Err(error) => app.plan_error = Some(error),
                    }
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
                cx.notify();
            });
        })
        .detach();
    }

    fn apply_session_diffs_response(&mut self, resp: novidia_host::SessionDiffsResponse) {
        if resp.diffs.is_empty() {
            return;
        }
        let turn_diff = TurnDiff {
            turn_id: format!("session-{}", resp.session_id),
            files: resp.diffs,
            total_added: resp.total_added,
            total_removed: resp.total_removed,
        };
        self.turn_diffs.insert(resp.session_id, vec![turn_diff]);
    }

    fn record_turn_diff_entry(&mut self, session_id: &str, entry: FileDiffEntry) {
        let turns = self.turn_diffs.entry(session_id.to_string()).or_default();
        let turn_id = entry
            .call_id
            .clone()
            .unwrap_or_else(|| format!("turn-{}", turns.len() + 1));
        if let Some(current) = turns.last_mut() {
            let duplicate = current.files.iter().any(|f| {
                f.path == entry.path
                    && f.created_at == entry.created_at
                    && f.call_id == entry.call_id
            });
            if !duplicate {
                current.total_added += entry.added;
                current.total_removed += entry.removed;
                current.files.push(entry);
            }
        } else {
            turns.push(TurnDiff {
                turn_id,
                total_added: entry.added,
                total_removed: entry.removed,
                files: vec![entry],
            });
        }
    }

    fn handle_global_sse_event(&mut self, event: GlobalSseEvent, cx: &mut Context<Self>) {
        if let Some(status) = session_status_from_agent_event(&event.kind) {
            if let Some(id) = event.session_id.as_deref() {
                set_session_status(&mut self.sessions, id, status);
                if status != "running" {
                    if let Some(approvals) = &mut self.approvals {
                        approvals.retain(|approval| approval.session_id.as_deref() != Some(id));
                    }
                    if let Some(questions) = &mut self.questions {
                        questions.retain(|question| question.session_id != id);
                    }
                }
            } else {
                self.refresh_sessions_async(cx);
            }
        }
        match event.kind.as_str() {
            "backend.state" => {
                if let Ok(state) = serde_json::from_value::<State>(event.data) {
                    self.online = true;
                    self.state = Some(state);
                }
            }
            "backend.resources" => {
                if let Ok(resources) = serde_json::from_value::<Resources>(event.data) {
                    self.resources = Some(resources);
                }
            }
            "backend.telemetry" => {
                if let Ok(telemetry) = serde_json::from_value::<Telemetry>(event.data) {
                    self.telemetry = Some(telemetry);
                }
            }
            "backend.orchestrator" => {
                if let Ok(orch) = serde_json::from_value::<Orchestrator>(event.data) {
                    self.orchestrator = Some(orch);
                    self.orchestrator_error = None;
                }
            }
            "backend.logs" => {
                if let Ok(logs) = serde_json::from_value::<Logs>(event.data) {
                    self.logs = logs.logs;
                }
            }
            "project.changed" => {
                if let Some(raw_projects) = event.data.get("projects")
                    && let Ok(remote) =
                        serde_json::from_value::<Vec<ProjectItem>>(raw_projects.clone())
                {
                    self.projects.sync_from_remote(&remote);
                    let _ = self.projects.save_default();
                    self.refresh_project_branches(cx);
                } else {
                    self.sync_projects_with_backend(cx);
                }
            }
            "host.connected" => {
                self.host_online = true;
                self.fetch_initial_snapshots(cx);
            }
            "host.disconnected" => {
                self.host_online = false;
            }
            "session.created" | "session.updated" | "session.renamed" | "session.cancelled" => {
                if let Some(session_val) = event.data.get("session") {
                    let parsed = HostSession {
                        id: session_val
                            .get("id")
                            .and_then(serde_json::Value::as_str)
                            .unwrap_or_default()
                            .to_string(),
                        title: session_val
                            .get("title")
                            .and_then(serde_json::Value::as_str)
                            .unwrap_or("Sessão sem título")
                            .to_string(),
                        model: session_val
                            .get("model")
                            .and_then(serde_json::Value::as_str)
                            .unwrap_or_default()
                            .to_string(),
                        status: session_val
                            .get("state")
                            .or_else(|| session_val.get("status"))
                            .and_then(serde_json::Value::as_str)
                            .unwrap_or("idle")
                            .to_string(),
                        updated_at: session_val
                            .get("updatedAt")
                            .or_else(|| session_val.get("updated_at"))
                            .and_then(serde_json::Value::as_str)
                            .unwrap_or_default()
                            .to_string(),
                        workspace: session_val
                            .get("workspace")
                            .and_then(serde_json::Value::as_str)
                            .map(str::trim)
                            .filter(|v| !v.is_empty())
                            .map(str::to_owned),
                        pinned: session_val
                            .get("pinned")
                            .and_then(serde_json::Value::as_bool)
                            .unwrap_or(false),
                        archived: session_val
                            .get("archived")
                            .and_then(serde_json::Value::as_bool)
                            .unwrap_or(false),
                    };
                    if !parsed.id.is_empty() {
                        if let Some(existing) =
                            self.sessions.iter_mut().find(|s| s.id == parsed.id)
                        {
                            *existing = parsed;
                        } else {
                            self.sessions.insert(0, parsed);
                        }
                    }
                } else {
                    self.refresh_sessions_async(cx);
                }
            }
            "session.deleted" => {
                let deleted_id = event
                    .data
                    .get("sessionId")
                    .and_then(serde_json::Value::as_str)
                    .map(str::to_owned)
                    .or(event.session_id);
                if let Some(id) = deleted_id {
                    self.sessions.retain(|s| s.id != id);
                    self.turn_diffs.remove(&id);
                    if self.active_session.as_deref() == Some(id.as_str()) {
                        self.active_session = None;
                        self.messages.clear();
                        self.pending_approval = None;
                        self.tool_events.clear();
                        self.live_text.clear();
                    }
                }
            }
            "approval.mode_changed" => {
                if let Some(mode_val) = event.data.get("mode")
                    && let Ok(mode) = serde_json::from_value::<ApprovalMode>(mode_val.clone())
                {
                    self.approval_mode = mode;
                }
            }
            "approval.requested" => {
                if let Ok(mut approval) = serde_json::from_value::<Approval>(event.data.clone()) {
                    if approval.session_id.is_none() {
                        approval.session_id = event.session_id.clone();
                    }
                    let target_session = approval.session_id.clone();
                    if target_session.is_none() {
                        self.refresh_approvals_async(cx);
                        return;
                    }
                    if self.active_session.as_deref() == target_session.as_deref() {
                        self.pending_approval = Some(HostApproval {
                            id: approval.id.clone(),
                            tool: approval.tool.clone(),
                            arguments: approval.arguments.to_string(),
                            session_id: approval.session_id.clone(),
                            human_title: approval.human_title.clone(),
                            human_description: approval.human_description.clone(),
                            target: approval.target.clone(),
                            risk_level: approval.risk_level.clone(),
                            diff_stats: approval.diff_stats,
                            created_at: approval.created_at.clone(),
                        });
                    }
                    let list = self.approvals.get_or_insert_with(Vec::new);
                    if !approval.id.is_empty() && !list.iter().any(|a| a.id == approval.id) {
                        list.push(approval);
                    }
                }
            }
            "approval.resolved" => {
                if let Some(id) = event.session_id.as_deref()
                    && self.sessions.iter().any(|session| {
                        session.id == id && session.status == "waiting_approval"
                    })
                {
                    set_session_status(&mut self.sessions, id, "running");
                }
                let resolved_id = event
                    .data
                    .get("id")
                    .or_else(|| {
                        event
                            .data
                            .get("outcome")
                            .and_then(|o| o.get("approvalId"))
                    })
                    .and_then(serde_json::Value::as_str)
                    .map(str::to_owned);
                if let Some(ref rid) = resolved_id {
                    if let Some(list) = &mut self.approvals {
                        list.retain(|a| a.id != *rid);
                    }
                    if self
                        .pending_approval
                        .as_ref()
                        .is_some_and(|p| p.id == *rid)
                    {
                        self.pending_approval = None;
                    }
                } else {
                    self.refresh_approvals_async(cx);
                }
            }
            "question.requested" | "question.answered" => {
                self.refresh_questions_async(cx);
            }
            "schedule.created" | "schedule.cancelled" | "schedule.toggled" | "schedule.triggered" => {
                self.refresh_schedules_async(cx);
            }
            "turn.diff" => {
                if let Ok(entry) = serde_json::from_value::<FileDiffEntry>(event.data)
                    && let Some(sid) = event.session_id.or_else(|| self.active_session.clone())
                {
                    self.record_turn_diff_entry(&sid, entry);
                }
            }
            "message.created" | "message.appended" => {
                if !self.sending
                    && let Some(sid) = self.active_session.clone()
                    && (event.session_id.is_none()
                        || event.session_id.as_deref() == Some(sid.as_str()))
                {
                    self.refresh_active_session_detail(sid, cx);
                }
            }
            kind if kind.starts_with("terminal.") => {
                // Terminais gerenciados pelo host/agente não devem acionar toasts de terminal interativo do usuário.
            }
            kind if (kind.starts_with("assistant.")
                || kind.starts_with("tool.")
                || kind.starts_with("agent.")) =>
            {
                // Se o stream dedicado da sessão não estiver aberto para esta sessão, atualiza pelo stream global.
                if let Some(sid) = event.session_id
                    && self.active_session.as_deref() == Some(sid.as_str())
                    && self.stream_session.as_deref() != Some(sid.as_str())
                {
                    let host_ev = HostEvent {
                        id: event.id.parse::<u64>().unwrap_or(0),
                        kind: event.kind,
                        data: event.data,
                    };
                    self.apply_session_stream_event(sid, host_ev, cx);
                }
            }
            _ => {}
        }
    }

    fn refresh_sessions_async(&self, cx: &mut Context<Self>) {
        let hc = self.host.clone();
        cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move { hc.sessions() })
                .await;
            if let Ok(sessions) = res {
                let _ = this.update(cx, |app, cx| {
                    app.sessions = sessions;
                    cx.notify();
                });
            }
        })
        .detach();
    }

    fn refresh_approvals_async(&self, cx: &mut Context<Self>) {
        let client = self.harness_api.clone();
        cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move { client.approvals() })
                .await;
            if let Ok(catalog) = res {
                let _ = this.update(cx, |app, cx| {
                    app.approvals = Some(catalog.approvals);
                    app.approvals_error = None;
                    cx.notify();
                });
            }
        })
        .detach();
    }

    fn refresh_questions_async(&self, cx: &mut Context<Self>) {
        let client = self.harness_api.clone();
        cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move { client.questions() })
                .await;
            if let Ok(catalog) = res {
                let _ = this.update(cx, |app, cx| {
                    for set in &catalog.questions {
                        for question in &set.questions {
                            let key = crate::ui::approvals::focus_key(&set.id, &question.id);
                            app.question_focuses
                                .entry(key)
                                .or_insert_with(|| cx.focus_handle());
                        }
                    }
                    app.questions = Some(catalog.questions);
                    app.questions_error = None;
                    cx.notify();
                });
            }
        })
        .detach();
    }

    fn refresh_schedules_async(&self, cx: &mut Context<Self>) {
        let client = self.harness_api.clone();
        cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move { client.schedules() })
                .await;
            if let Ok(catalog) = res {
                let _ = this.update(cx, |app, cx| {
                    app.schedules = Some(catalog.schedules);
                    app.schedules_error = None;
                    cx.notify();
                });
            }
        })
        .detach();
    }

    fn refresh_active_session_detail(&self, session_id: String, cx: &mut Context<Self>) {
        let client = self.host.clone();
        cx.spawn(async move |this, cx| {
            let sid = session_id.clone();
            let (detail, diffs) = cx
                .background_executor()
                .spawn(async move {
                    (
                        client.session_detail(&sid).ok(),
                        client.session_diffs(&sid).ok(),
                    )
                })
                .await;
            let _ = this.update(cx, |app, cx| {
                if app.active_session.as_deref() == Some(session_id.as_str()) {
                    if let Some(detail) = detail {
                        app.pending_approval = detail.pending_approval.map(approval_from_pending);
                        if !app.sending {
                            app.messages = detail
                                .messages
                                .into_iter()
                                .map(|m| HostMessage {
                                    id: m.id,
                                    role: m.role,
                                    text: m.text,
                                    created_at: m.created_at,
                                    blocks: m.blocks,
                                })
                                .collect();
                        }
                    }
                    if let Some(diffs) = diffs {
                        app.apply_session_diffs_response(diffs);
                    }
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Exibe uma notificação temporária (toast) e agenda o fechamento automático.
    ///
    /// Se já houver um toast visível, o novo entra em uma fila curta em vez de
    /// substituí-lo abruptamente — cada um aparece com sua própria animação.
    pub fn notify_toast(&mut self, message: impl Into<String>, cx: &mut Context<Self>) {
        let message = message.into();
        let kind = classify_toast(&message);
        if self.message.is_some() {
            if self.toast_queue.len() >= 3 {
                self.toast_queue.pop_front();
            }
            self.toast_queue.push_back((message, kind));
            return;
        }
        self.show_toast(message, kind, cx);
    }

    /// Mostra um toast imediatamente e agenda o auto-dismiss conforme a severidade.
    fn show_toast(&mut self, message: String, kind: ToastKind, cx: &mut Context<Self>) {
        self.toast_id = self.toast_id.wrapping_add(1);
        let current_id = self.toast_id;
        self.toast_closing = false;
        self.toast_kind = kind;
        self.message = Some(message);
        cx.notify();
        // Erros ficam visíveis por mais tempo: exigem leitura e decisão.
        let secs = match kind {
            ToastKind::Error => 8,
            _ => 4,
        };
        cx.spawn(async move |this, cx| {
            Timer::after(Duration::from_secs(secs)).await;
            let _ = this.update(cx, |app, cx| {
                if app.toast_id == current_id && app.message.is_some() && !app.toast_closing {
                    app.dismiss_toast(cx);
                }
            });
        })
        .detach();
    }

    /// Fecha o toast ativo com animação de saída suave e exibe o próximo da fila, se houver.
    pub fn dismiss_toast(&mut self, cx: &mut Context<Self>) {
        if self.message.is_none() || self.toast_closing {
            return;
        }
        let current_id = self.toast_id;
        self.toast_closing = true;
        cx.notify();
        cx.spawn(async move |this, cx| {
            Timer::after(crate::ui::motion::DURATION_EXIT).await;
            let _ = this.update(cx, |app, cx| {
                if app.toast_id == current_id && app.toast_closing {
                    app.message = None;
                    app.toast_closing = false;
                    if let Some((next_message, next_kind)) = app.toast_queue.pop_front() {
                        app.show_toast(next_message, next_kind, cx);
                    } else {
                        cx.notify();
                    }
                }
            });
        })
        .detach();
    }

    /// Fecha o modal de projetos com animação de saída suave.
    pub fn close_projects_dialog(&mut self, cx: &mut Context<Self>) {
        if !self.projects_open || self.projects_closing {
            return;
        }
        self.projects_closing = true;
        cx.notify();
        cx.spawn(async move |this, cx| {
            Timer::after(crate::ui::motion::DURATION_EXIT).await;
            let _ = this.update(cx, |app, cx| {
                if app.projects_closing {
                    app.projects_open = false;
                    app.projects_closing = false;
                    app.projects_error = None;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Fecha o modal de atalhos com animação de saída suave.
    pub fn close_shortcuts_dialog(&mut self, cx: &mut Context<Self>) {
        if !self.shortcuts_open || self.shortcuts_closing {
            return;
        }
        self.shortcuts_closing = true;
        cx.notify();
        cx.spawn(async move |this, cx| {
            Timer::after(crate::ui::motion::DURATION_EXIT).await;
            let _ = this.update(cx, |app, cx| {
                if app.shortcuts_closing {
                    app.shortcuts_open = false;
                    app.shortcuts_closing = false;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Abre o assistente inicial (onboarding).
    pub fn open_onboarding(&mut self, cx: &mut Context<Self>) {
        self.onboarding_open = true;
        self.onboarding_closing = false;
        self.onboarding_step = 0;
        self.onboarding_error = None;
        self.onboarding_project_input = self.projects.active_workspace().display().to_string();
        cx.notify();
    }

    /// Fecha o assistente inicial com animação de saída e opcionalmente marca como concluído.
    pub fn close_onboarding(&mut self, mark_completed: bool, cx: &mut Context<Self>) {
        if !self.onboarding_open || self.onboarding_closing {
            return;
        }
        if mark_completed {
            self.layout.complete_onboarding();
        }
        self.onboarding_closing = true;
        cx.notify();
        cx.spawn(async move |this, cx| {
            Timer::after(crate::ui::motion::DURATION_EXIT).await;
            let _ = this.update(cx, |app, cx| {
                if app.onboarding_closing {
                    app.onboarding_open = false;
                    app.onboarding_closing = false;
                    app.onboarding_error = None;
                    if mark_completed {
                        app.notify_toast("Configuração inicial concluída!", cx);
                    }
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Avança para a próxima etapa do onboarding (ou conclui na última).
    pub fn next_onboarding_step(&mut self, cx: &mut Context<Self>) {
        self.onboarding_error = None;
        if self.onboarding_step >= 3 {
            self.close_onboarding(true, cx);
        } else {
            self.onboarding_step += 1;
            cx.notify();
        }
    }

    /// Volta para a etapa anterior do onboarding.
    pub fn prev_onboarding_step(&mut self, cx: &mut Context<Self>) {
        self.onboarding_error = None;
        if self.onboarding_step > 0 {
            self.onboarding_step -= 1;
            cx.notify();
        }
    }

    /// Abre o seletor nativo de diretório durante o onboarding.
    pub fn browse_onboarding_directory(&mut self, cx: &mut Context<Self>) {
        let initial = Some(self.projects.active_workspace());
        cx.spawn(async move |this, cx| {
            let picked = cx
                .background_executor()
                .spawn(async move { pick_directory_dialog(initial.as_deref()) })
                .await;
            let _ = this.update(cx, |app, cx| match picked {
                Ok(Some(path)) => {
                    app.onboarding_project_input = path.display().to_string();
                    app.apply_onboarding_project(path, cx);
                }
                Ok(None) => {}
                Err(err) => {
                    app.onboarding_error = Some(err);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Valida e define o primeiro projeto selecionado no onboarding.
    pub fn apply_onboarding_project(
        &mut self,
        path: std::path::PathBuf,
        cx: &mut Context<Self>,
    ) -> bool {
        match self.projects.select_or_add(&path) {
            Ok(entry) => {
                if let Err(err) = self.projects.save_default() {
                    self.onboarding_error = Some(err);
                    cx.notify();
                    return false;
                }
                self.onboarding_error = None;
                self.onboarding_project_input = entry.path.display().to_string();
                self.switch_project(entry.path, cx);
                true
            }
            Err(err) => {
                self.onboarding_error = Some(err);
                cx.notify();
                false
            }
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

    /// Cria uma nova tarefa agendada a partir do formulário da seção Agenda.
    pub fn submit_schedule_form(&mut self, cx: &mut Context<Self>) {
        let prompt = self.schedule_prompt_input.trim().to_string();
        if prompt.is_empty() {
            self.schedule_form_error = Some("Digite o comando ou instrução da tarefa.".to_string());
            cx.notify();
            return;
        }
        let raw_val = self.schedule_rule_value.trim().to_string();
        let rule = match self.schedule_rule_kind.as_str() {
            "every" => {
                let mins: i64 = raw_val.parse().unwrap_or(0);
                if mins < 1 {
                    self.schedule_form_error =
                        Some("Informe o intervalo em minutos (mínimo 1).".to_string());
                    cx.notify();
                    return;
                }
                crate::api::models::ScheduleRule {
                    kind: "every".to_string(),
                    every_seconds: Some(mins * 60),
                    ..Default::default()
                }
            }
            "after" => {
                let mins: i64 = raw_val.parse().unwrap_or(0);
                if mins < 1 {
                    self.schedule_form_error =
                        Some("Informe o atraso em minutos (mínimo 1).".to_string());
                    cx.notify();
                    return;
                }
                crate::api::models::ScheduleRule {
                    kind: "after".to_string(),
                    after_seconds: Some(mins * 60),
                    ..Default::default()
                }
            }
            "at" => {
                if raw_val.is_empty() {
                    self.schedule_form_error =
                        Some("Informe o horário (ex.: 09:00 ou RFC3339).".to_string());
                    cx.notify();
                    return;
                }
                crate::api::models::ScheduleRule {
                    kind: "at".to_string(),
                    at: Some(raw_val),
                    ..Default::default()
                }
            }
            "cron" => {
                if raw_val.is_empty() {
                    self.schedule_form_error =
                        Some("Informe a expressão cron (ex.: 0 9 * * *).".to_string());
                    cx.notify();
                    return;
                }
                crate::api::models::ScheduleRule {
                    kind: "cron".to_string(),
                    expression: Some(raw_val),
                    ..Default::default()
                }
            }
            _ => {
                self.schedule_form_error = Some("Tipo de regra inválido.".to_string());
                cx.notify();
                return;
            }
        };

        self.schedule_form_error = None;
        let client = self.harness_api.clone();
        let session_id = self.active_session.clone();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    client.create_schedule(None, &prompt, &rule, session_id.as_deref())?;
                    client.schedules()
                })
                .await;
            let _ = this.update(cx, |app, cx| match result {
                Ok(schedules) => {
                    app.schedules = Some(schedules.schedules);
                    app.schedules_error = None;
                    app.schedule_form_open = false;
                    app.schedule_prompt_input.clear();
                    app.notify_toast("Tarefa agendada com sucesso.", cx);
                }
                Err(error) => {
                    app.schedule_form_error = Some(error);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Remove uma tarefa agendada.
    pub fn cancel_schedule(&mut self, id: String, cx: &mut Context<Self>) {
        let client = self.harness_api.clone();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    client.cancel_schedule(&id)?;
                    client.schedules()
                })
                .await;
            let _ = this.update(cx, |app, cx| match result {
                Ok(schedules) => {
                    app.schedules = Some(schedules.schedules);
                    app.notify_toast("Agendamento removido.", cx);
                }
                Err(error) => app.notify_toast(format!("Falha ao remover: {}", error), cx),
            });
        })
        .detach();
    }

    /// Pausa ou retoma uma tarefa agendada.
    pub fn toggle_schedule_pause(&mut self, id: String, paused: bool, cx: &mut Context<Self>) {
        let client = self.harness_api.clone();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    client.toggle_schedule(&id, paused)?;
                    client.schedules()
                })
                .await;
            let _ = this.update(cx, |app, cx| match result {
                Ok(schedules) => {
                    app.schedules = Some(schedules.schedules);
                    app.notify_toast(
                        if paused {
                            "Agendamento pausado."
                        } else {
                            "Agendamento retomado."
                        },
                        cx,
                    );
                }
                Err(error) => app.notify_toast(format!("Falha ao atualizar: {}", error), cx),
            });
        })
        .detach();
    }

    /// Dispara imediatamente uma tarefa agendada.
    pub fn run_schedule_now(&mut self, id: String, cx: &mut Context<Self>) {
        let client = self.harness_api.clone();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    client.run_schedule(&id)?;
                    client.schedules()
                })
                .await;
            let _ = this.update(cx, |app, cx| match result {
                Ok(schedules) => {
                    app.schedules = Some(schedules.schedules);
                    app.notify_toast("Tarefa disparada para execução.", cx);
                }
                Err(error) => app.notify_toast(format!("Falha ao executar: {}", error), cx),
            });
        })
        .detach();
    }

    /// Diretório alvo para instalação de skills do Novidia.
    pub fn skill_install_root(&self) -> std::path::PathBuf {
        if self.skill_scope_project {
            self.projects.active_workspace().join(".novidia").join("skills")
        } else if let Some(home) = std::env::var_os("HOME") {
            std::path::PathBuf::from(home).join(".novidia").join("skills")
        } else {
            self.projects.active_workspace().join(".novidia").join("skills")
        }
    }

    /// Instala uma nova skill a partir do formulário em `Plugins / Skills`.
    pub fn install_skill_from_form(&mut self, cx: &mut Context<Self>) {
        let name = self.skill_name_input.trim().to_string();
        let desc = self.skill_desc_input.trim().to_string();
        let body = self.skill_body_input.trim().to_string();
        if name.is_empty() {
            self.skill_form_error = Some("Informe o nome da skill (ex.: revisar-pr).".to_string());
            cx.notify();
            return;
        }
        if desc.is_empty() {
            self.skill_form_error = Some("Informe uma descrição curta para a skill.".to_string());
            cx.notify();
            return;
        }
        let slug: String = name
            .to_lowercase()
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
            .collect::<String>()
            .trim_matches('-')
            .to_string();
        if slug.is_empty() {
            self.skill_form_error = Some("Nome inválido para diretório da skill.".to_string());
            cx.notify();
            return;
        }

        let target_dir = self.skill_install_root().join(&slug);
        if let Err(err) = std::fs::create_dir_all(&target_dir) {
            self.skill_form_error = Some(format!("Não foi possível criar pasta: {}", err));
            cx.notify();
            return;
        }
        let content_body = if body.is_empty() {
            format!("Instruções da skill **{}**:\n\n- {}\n", name, desc)
        } else {
            body
        };
        let skill_md = format!(
            "---\nname: {}\ndescription: {}\n---\n\n{}\n",
            slug, desc, content_body
        );
        if let Err(err) = std::fs::write(target_dir.join("SKILL.md"), skill_md) {
            self.skill_form_error = Some(format!("Falha ao gravar SKILL.md: {}", err));
            cx.notify();
            return;
        }

        self.skill_form_error = None;
        self.skill_form_open = false;
        self.skill_name_input.clear();
        self.skill_desc_input.clear();
        self.skill_body_input.clear();
        self.reload_skills_catalog(cx);
        self.notify_toast(
            format!("Skill `{}` instalada em .dsh/skills!", slug),
            cx,
        );
    }

    /// Importa uma pasta de skill local (contendo `SKILL.md`) para `.dsh/skills`.
    pub fn import_skill_folder(&mut self, cx: &mut Context<Self>) {
        let initial = Some(self.projects.active_workspace());
        let install_root = self.skill_install_root();
        cx.spawn(async move |this, cx| {
            let picked = cx
                .background_executor()
                .spawn(async move { pick_directory_dialog(initial.as_deref()) })
                .await;
            let _ = this.update(cx, |app, cx| match picked {
                Ok(Some(src_dir)) => {
                    let has_skill = src_dir.join("SKILL.md").is_file();
                    if !has_skill {
                        app.skill_form_error = Some(
                            "A pasta selecionada precisa conter um arquivo `SKILL.md`.".to_string(),
                        );
                        cx.notify();
                        return;
                    }
                    let Some(folder_name) = src_dir.file_name().and_then(|n| n.to_str()) else {
                        app.skill_form_error = Some("Nome de pasta inválido.".to_string());
                        cx.notify();
                        return;
                    };
                    let dest_dir = install_root.join(folder_name);
                    if let Err(err) = copy_dir_recursive(&src_dir, &dest_dir) {
                        app.skill_form_error = Some(format!("Falha ao copiar skill: {}", err));
                        cx.notify();
                        return;
                    }
                    app.skill_form_error = None;
                    app.reload_skills_catalog(cx);
                    app.notify_toast(format!("Skill `{}` importada!", folder_name), cx);
                }
                Ok(None) => {}
                Err(err) => {
                    app.skill_form_error = Some(err);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Recarrega o catálogo de skills/MCP/tools do host.
    pub fn reload_skills_catalog(&mut self, cx: &mut Context<Self>) {
        let client = self.harness_api.clone();
        let root = self.projects.active_workspace().to_string_lossy().into_owned();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { client.skills(Some(&root)) })
                .await;
            let _ = this.update(cx, |app, cx| match result {
                Ok(skills) => {
                    app.harness_skills = Some(skills.skills);
                    app.harness_skills_error = None;
                    cx.notify();
                }
                Err(error) => {
                    app.harness_skills_error = Some(error);
                    cx.notify();
                }
            });
        })
        .detach();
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

    /// Registra o fechamento de um popover por clique externo (debounce de reabertura no gatilho).
    pub fn note_popover_dismissed(&mut self) {
        self.popover_guard = Some(Instant::now());
    }

    /// Consome a guarda de popover se ocorreu há menos de 250ms.
    pub fn consume_popover_guard(&mut self) -> bool {
        if let Some(at) = self.popover_guard
            && at.elapsed() < Duration::from_millis(250)
        {
            self.popover_guard = None;
            return true;
        }
        self.popover_guard = None;
        false
    }

    /// Alterna o popover de seleção de modelo sem reabrir ao clicar no gatilho.
    pub fn toggle_model_picker(&mut self, cx: &mut Context<Self>) {
        if self.consume_popover_guard() {
            self.model_picker_open = false;
            cx.notify();
            return;
        }
        self.context_popover_open = false;
        self.mode_picker_open = false;
        self.model_picker_open = !self.model_picker_open;
        cx.notify();
    }

    /// Alterna o popover de modo de aprovação (`normal | accept_edits | yolo`).
    pub fn toggle_mode_picker(&mut self, cx: &mut Context<Self>) {
        if self.consume_popover_guard() {
            self.mode_picker_open = false;
            cx.notify();
            return;
        }
        self.model_picker_open = false;
        self.context_popover_open = false;
        self.mode_picker_open = !self.mode_picker_open;
        cx.notify();
    }

    /// Alterna o popover de contexto sem reabrir ao clicar no gatilho.
    pub fn toggle_context_popover(&mut self, cx: &mut Context<Self>) {
        if self.consume_popover_guard() {
            self.context_popover_open = false;
            cx.notify();
            return;
        }
        self.model_picker_open = false;
        self.mode_picker_open = false;
        self.context_popover_open = !self.context_popover_open;
        cx.notify();
    }

    /// Rola o transcript da conversa para o fim e ativa o acompanhamento automático.
    pub fn scroll_chat_to_bottom(&mut self, cx: &mut Context<Self>) {
        self.chat_following = true;
        self.chat_scroll.scroll_to_bottom();
        crate::ui::conversation::scroll_to_bottom();
        cx.notify();
    }

    /// Atualiza `chat_following` sem brigar com a rolagem do usuário durante streaming.
    pub fn sync_chat_scroll_follow(&mut self) {
        let max_offset = self.chat_scroll.max_offset().height;
        let current_y = self.chat_scroll.offset().y;
        let at_bottom =
            max_offset <= gpui::px(8.) || (current_y + max_offset).abs() <= gpui::px(24.);
        if at_bottom && !self.chat_following {
            self.chat_following = true;
        }
        let streaming = self.sending || !self.live_text.is_empty();
        // Ao abrir uma conversa (e enquanto o usuário não rolou para cima) o
        // transcript acompanha o fim, não só durante o streaming.
        let _ = streaming;
        if self.chat_following {
            self.chat_scroll.scroll_to_bottom();
        }
    }

    /// Alterna o modo Waiter Inteligente no orquestrador (`POST /dashboard/orchestrator`).
    pub fn set_waiter_enabled(&mut self, enabled: bool, cx: &mut Context<Self>) {
        if let Some(orch) = &mut self.orchestrator {
            orch.config.waiter_enabled = enabled;
        }
        cx.notify();
        let origin = self.origin.trim_end_matches('/').to_string();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    let http = reqwest::blocking::Client::builder()
                        .timeout(Duration::from_secs(5))
                        .build()
                        .map_err(|e| e.to_string())?;
                    let resp = http
                        .post(format!("{origin}/dashboard/orchestrator"))
                        .json(&serde_json::json!({
                            "action": "configure",
                            "config": { "waiterEnabled": enabled }
                        }))
                        .send()
                        .map_err(|e| e.to_string())?;
                    if !resp.status().is_success() {
                        return Err(format!("HTTP {}", resp.status()));
                    }
                    let body: serde_json::Value = resp.json().map_err(|e| e.to_string())?;
                    Ok::<_, String>(body)
                })
                .await;
            let _ = this.update(cx, |app, cx| match result {
                Ok(body) => {
                    if let Some(orch_val) = body.get("orchestrator")
                        && let Ok(parsed) =
                            serde_json::from_value::<Orchestrator>(orch_val.clone())
                    {
                        app.orchestrator = Some(parsed);
                    }
                    app.notify_toast(
                        if enabled {
                            "Waiter Inteligente ativado."
                        } else {
                            "Waiter Inteligente desativado."
                        },
                        cx,
                    );
                }
                Err(error) => {
                    if let Some(orch) = &mut app.orchestrator {
                        orch.config.waiter_enabled = !enabled;
                    }
                    app.notify_toast(format!("Falha ao atualizar orquestrador: {error}"), cx);
                }
            });
        })
        .detach();
    }

    /// Altera o modo global de aprovação (`POST /approval-mode`).
    pub fn set_approval_mode(&mut self, mode: ApprovalMode, cx: &mut Context<Self>) {
        self.mode_picker_open = false;
        let previous = self.approval_mode;
        self.approval_mode = mode;
        cx.notify();

        let client = self.host.clone();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { client.set_approval_mode(mode) })
                .await;
            let _ = this.update(cx, |app, cx| match result {
                Ok(saved) => {
                    app.approval_mode = saved;
                    cx.notify();
                }
                Err(error) => {
                    app.approval_mode = previous;
                    app.notify_toast(format!("Falha ao alterar modo de aprovação: {error}"), cx);
                }
            });
        })
        .detach();
    }

    /// Resolve uma aprovação explícita com decisão (`approve` | `allow_session` | `deny`).
    pub fn resolve_approval_decision(
        &mut self,
        id: String,
        decision: ApprovalDecisionInput,
        cx: &mut Context<Self>,
    ) {
        let client = self.host.clone();
        let session = self.active_session.clone();
        let approval_id = id.clone();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    client.approve_decision(&approval_id, decision, session.as_deref())
                })
                .await;
            let _ = this.update(cx, |app, cx| match result {
                Ok(_) => {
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
                    let msg = match decision {
                        ApprovalDecisionInput::Approve => "Tool aprovada.",
                        ApprovalDecisionInput::AllowSession => "Permitida nesta sessão.",
                        ApprovalDecisionInput::Deny => "Tool recusada.",
                    };
                    app.notify_toast(msg, cx);
                }
                Err(error) => {
                    app.notify_toast(format!("Falha na aprovação: {error}"), cx);
                }
            });
        })
        .detach();
    }

    /// Alterna fixação (`pinned`) de uma sessão (`PATCH /sessions/{id}`).
    pub fn pin_session(&mut self, id: String, pinned: bool, cx: &mut Context<Self>) {
        if let Some(existing) = self.sessions.iter_mut().find(|s| s.id == id) {
            existing.pinned = pinned;
            cx.notify();
        }
        let client = self.host.clone();
        cx.spawn(async move |this, cx| {
            let patch = UpdateSessionRequest {
                pinned: Some(pinned),
                ..Default::default()
            };
            let result = cx
                .background_executor()
                .spawn(async move { client.update_session(&id, &patch) })
                .await;
            if let Err(error) = result {
                let _ = this.update(cx, |app, cx| {
                    app.notify_toast(format!("Falha ao atualizar sessão: {error}"), cx);
                });
            }
        })
        .detach();
    }

    /// Arquiva ou desarquiva uma sessão (`PATCH /sessions/{id}`).
    pub fn archive_session(&mut self, id: String, archived: bool, cx: &mut Context<Self>) {
        if let Some(existing) = self.sessions.iter_mut().find(|s| s.id == id) {
            existing.archived = archived;
            cx.notify();
        }
        let client = self.host.clone();
        cx.spawn(async move |this, cx| {
            let patch = UpdateSessionRequest {
                archived: Some(archived),
                ..Default::default()
            };
            let result = cx
                .background_executor()
                .spawn(async move { client.update_session(&id, &patch) })
                .await;
            if let Err(error) = result {
                let _ = this.update(cx, |app, cx| {
                    app.notify_toast(format!("Falha ao arquivar sessão: {error}"), cx);
                });
            }
        })
        .detach();
    }

    /// Renomeia uma sessão (`PATCH /sessions/{id}`).
    pub fn rename_session(&mut self, id: String, title: String, cx: &mut Context<Self>) {
        let trimmed = title.trim().to_string();
        if trimmed.is_empty() {
            return;
        }
        if let Some(existing) = self.sessions.iter_mut().find(|s| s.id == id) {
            existing.title = trimmed.clone();
            cx.notify();
        }
        let client = self.host.clone();
        cx.spawn(async move |this, cx| {
            let patch = UpdateSessionRequest {
                title: Some(trimmed),
                ..Default::default()
            };
            let result = cx
                .background_executor()
                .spawn(async move { client.update_session(&id, &patch) })
                .await;
            if let Err(error) = result {
                let _ = this.update(cx, |app, cx| {
                    app.notify_toast(format!("Falha ao renomear sessão: {error}"), cx);
                });
            }
        })
        .detach();
    }

    /// Remove uma sessão (`DELETE /sessions/{id}`).
    pub fn delete_session(&mut self, id: String, cx: &mut Context<Self>) {
        let client = self.host.clone();
        let target = id.clone();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { client.delete_session(&target) })
                .await;
            let _ = this.update(cx, |app, cx| match result {
                Ok(()) => {
                    app.sessions.retain(|s| s.id != id);
                    app.turn_diffs.remove(&id);
                    if app.active_session.as_deref() == Some(id.as_str()) {
                        app.active_session = None;
                        app.messages.clear();
                        app.pending_approval = None;
                        app.tool_events.clear();
                        app.live_text.clear();
                    }
                    app.notify_toast("Sessão removida.", cx);
                }
                Err(error) => {
                    app.notify_toast(format!("Falha ao remover sessão: {error}"), cx);
                }
            });
        })
        .detach();
    }

    /// Cria uma sessão nova no host local e abre sua conversa.
    pub fn create_session(&mut self, cx: &mut Context<Self>) {
        let workspace = self.backend.workspace();
        self.create_session_in_workspace(workspace, cx);
    }

    /// Cria uma sessão nova diretamente no workspace informado (trocando o projeto ativo se necessário).
    pub fn create_session_in_workspace(
        &mut self,
        workspace: std::path::PathBuf,
        cx: &mut Context<Self>,
    ) {
        if normalize_workspace_path(&workspace.to_string_lossy())
            != normalize_workspace_path(&self.backend.workspace().to_string_lossy())
            && workspace.is_dir()
        {
            self.switch_project(workspace.clone(), cx);
        }
        self.section = Section::Conversation;
        self.layout.narrow_expanded = false;
        self.model_picker_open = false;
        self.mode_picker_open = false;
        self.context_popover_open = false;
        let client = self.host.clone();
        let model = self.selected_model.clone();
        let workspace_str = workspace.to_string_lossy().to_string();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    client.create_session(
                        Some("Nova sessão"),
                        model.as_deref(),
                        Some(&workspace_str),
                    )
                })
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
                    app.chat_following = true;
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
        if (trimmed.is_empty() && !has_pending_images()) || self.sending {
            return;
        }
        self.section = Section::Conversation;
        self.layout.narrow_expanded = false;
        self.model_picker_open = false;
        self.mode_picker_open = false;
        self.context_popover_open = false;
        self.sending = true;
        self.chat_following = true;
        self.turn_started_at = Some(Instant::now());
        self.turn_first_token_at = None;
        self.turn_tool_count = 0;
        let images = take_pending_images();
        self.draft.clear();
        self.live_text.clear();
        self.tool_events.clear();
        self.messages.clear();
        self.messages.push(HostMessage {
            role: "user".to_string(),
            text: trimmed.clone(),
            ..Default::default()
        });
        self.chat_scroll.scroll_to_bottom();
        crate::ui::conversation::scroll_to_bottom();
        cx.notify();

        let client = self.host.clone();
        let model = self.selected_model.clone();
        let workspace = self.backend.workspace().to_string_lossy().to_string();
        let plan_mode = self.layout.plan_mode;
        cx.spawn(async move |this, cx| {
            let create_client = client.clone();
            let create_model = model.clone();
            let create_workspace = workspace;
            let derived_title = derive_session_title(&trimmed);
            let created = cx
                .background_executor()
                .spawn(async move {
                    create_client.create_session(
                        Some(&derived_title),
                        create_model.as_deref(),
                        Some(&create_workspace),
                    )
                })
                .await;

            let session = match created {
                Ok(session) => session,
                Err(error) => {
                    let _ = this.update(cx, |app, cx| {
                        app.sending = false;
                        app.turn_started_at = None;
                        app.messages.clear();
                        restore_pending_images(images);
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
                set_session_status(&mut app.sessions, &id, "running");
                // Abre o stream SSE antes de disparar o POST para não perder deltas iniciais.
                app.open_stream(id.clone(), cx);
                cx.notify();
            });

            let send_client = client.clone();
            let send_id = id.clone();
            let send_text = trimmed.clone();
            let send_model = model;
            let sending_images = images.clone();
            let result = cx
                .background_executor()
                .spawn(async move {
                    send_client.send_message(
                        &send_id,
                        &send_text,
                        send_model.as_deref(),
                        plan_mode,
                        sending_images
                            .iter()
                            .map(|image| image.attachment())
                            .collect(),
                    )
                })
                .await;

            if let Err(error) = result {
                let _ = this.update(cx, |app, cx| {
                    set_session_status(&mut app.sessions, &id, "idle");
                    if app.active_session.as_deref() == Some(id.as_str()) {
                        app.sending = false;
                        app.turn_started_at = None;
                        app.messages.clear();
                    }
                    restore_pending_images(images);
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
        let decision = if approved {
            ApprovalDecisionInput::Approve
        } else {
            ApprovalDecisionInput::Deny
        };
        if !approval.id.is_empty() {
            self.resolve_approval_decision(approval.id, decision, cx);
            return;
        }
        let client = self.host.clone();
        let session = self.active_session.clone();
        let tool = approval.tool.clone();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { client.approve_tool(&tool, session.as_deref(), None, approved) })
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

    /// Inicia renomeação inline de uma sessão na sidebar.
    pub fn start_rename_session(
        &mut self,
        id: String,
        current_title: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.renaming_session_id = Some(id);
        self.rename_session_input = current_title;
        self.rename_session_focus.focus(window);
        cx.notify();
    }

    /// Confirma renomeação inline da sessão ativa na sidebar.
    pub fn commit_rename_session(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self.renaming_session_id.take() else {
            return;
        };
        let next_title = std::mem::take(&mut self.rename_session_input);
        self.rename_session(id, next_title, cx);
        cx.notify();
    }

    /// Cancela renomeação inline da sessão.
    pub fn cancel_rename_session(&mut self, cx: &mut Context<Self>) {
        self.renaming_session_id = None;
        self.rename_session_input.clear();
        cx.notify();
    }

    /// Seleciona uma sessão, carrega o histórico imediato (`SessionDetail` + `TurnDiff`) e abre o stream SSE.
    pub fn select_session(&mut self, id: String, cx: &mut Context<Self>) {
        if self.active_session.as_deref() != Some(id.as_str()) || self.section != Section::Conversation
        {
            self.nav_back
                .push((self.section, self.active_session.clone()));
            if self.nav_back.len() > 32 {
                self.nav_back.remove(0);
            }
            self.nav_forward.clear();
        }
        self.select_session_without_history(id, cx);
    }

    fn select_session_without_history(&mut self, id: String, cx: &mut Context<Self>) {
        let changed = self.active_session.as_deref() != Some(id.as_str());
        let session = self.sessions.iter().find(|session| session.id == id);
        let session_workspace = session.and_then(|session| session.workspace.clone());
        let session_running = session.is_some_and(|session| {
            matches!(session.status.as_str(), "running" | "busy" | "waiting_approval")
        });
        if let Some(ws_raw) = session_workspace {
            let ws_path = std::path::PathBuf::from(&ws_raw);
            if ws_path.is_dir()
                && normalize_workspace_path(&ws_raw)
                    != normalize_workspace_path(&self.backend.workspace().to_string_lossy())
            {
                self.switch_project(ws_path, cx);
            }
        }
        self.section = Section::Conversation;
        self.layout.narrow_expanded = false;
        self.model_picker_open = false;
        self.mode_picker_open = false;
        self.context_popover_open = false;
        self.active_session = Some(id.clone());
        if changed {
            self.messages.clear();
            self.pending_approval = None;
            self.live_text.clear();
            self.tool_events.clear();
            self.sending = session_running;
            self.turn_started_at = None;
            self.turn_first_token_at = None;
            self.turn_tool_count = 0;
            self.turn_stats.clear();
            self.last_turn_stats = None;
            self.chat_following = true;
        }
        self.open_stream(id.clone(), cx);
        cx.notify();

        if changed {
            let client = self.host.clone();
            cx.spawn(async move |this, cx| {
                let target = id.clone();
                let (detail, diffs) = cx
                    .background_executor()
                    .spawn(async move {
                        let detail = client.session_detail(&target).ok();
                        let diffs = client.session_diffs(&target).ok();
                        (detail, diffs)
                    })
                    .await;
                let _ = this.update(cx, |app, cx| {
                    if app.active_session.as_deref() == Some(id.as_str()) {
                        if let Some(detail) = detail {
                            app.pending_approval =
                                detail.pending_approval.map(approval_from_pending);
                            app.messages = detail
                                .messages
                                .into_iter()
                                .map(|m| HostMessage {
                                    id: m.id,
                                    role: m.role,
                                    text: m.text,
                                    created_at: m.created_at,
                                    blocks: m.blocks,
                                })
                                .collect();
                        }
                        if let Some(diffs) = diffs {
                            app.apply_session_diffs_response(diffs);
                        }
                        cx.notify();
                    }
                });
            })
            .detach();
        }
    }

    /// Abre (ou troca) o stream SSE da sessão com wakeup imediato (sem polling de 25ms).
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

        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<HostEvent>();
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
                    let _ = tx.send(event);
                });
                if stop.load(Ordering::Relaxed) {
                    break;
                }
                std::thread::sleep(Duration::from_millis(350));
            }
        });

        let watched_session = session;
        cx.spawn(async move |this, cx| {
            while let Some(first) = rx.recv().await {
                let mut batch = vec![first];
                while let Ok(more) = rx.try_recv() {
                    batch.push(more);
                }
                let still_active = this
                    .read_with(cx, |app: &Playground, _| {
                        app.stream_session.as_deref() == Some(watched_session.as_str())
                    })
                    .unwrap_or(false);
                if !still_active {
                    break;
                }
                let _ = this.update(cx, |app, cx| {
                    for event in batch {
                        app.apply_session_stream_event(watched_session.clone(), event, cx);
                    }
                    cx.notify();
                });
            }
        })
        .detach();
    }

    fn apply_session_stream_event(
        &mut self,
        watched_session: String,
        event: HostEvent,
        cx: &mut Context<Self>,
    ) {
        let mut refresh_messages = false;
        let mut refresh_approval = false;
        let mut finished_stats: Option<TurnStats> = None;

        match event.kind.as_str() {
            "agent.started" => {
                self.sending = true;
                self.live_text.clear();
                self.tool_events.clear();
                self.turn_started_at = Some(Instant::now());
                self.turn_first_token_at = None;
                self.turn_tool_count = 0;
            }
            "assistant.delta" => {
                if !self.sending {
                    return;
                }
                if let Some(text) = event.data.get("text").and_then(|value| value.as_str()) {
                    if self.turn_first_token_at.is_none() && !text.is_empty() {
                        self.turn_first_token_at = Some(Instant::now());
                    }
                    self.live_text.push_str(text);
                    if self.chat_following {
                        self.chat_scroll.scroll_to_bottom();
                        crate::ui::conversation::scroll_if_following();
                    }
                }
            }
            "turn.diff" => {
                if let Ok(entry) = serde_json::from_value::<FileDiffEntry>(event.data.clone()) {
                    self.record_turn_diff_entry(&watched_session, entry);
                }
            }
            "agent.done" | "agent.finished" => {
                let duration_ms = self
                    .turn_started_at
                    .map(|started| started.elapsed().as_millis() as u64)
                    .unwrap_or(0);
                let ttft_ms = self.turn_started_at.and_then(|started| {
                    self.turn_first_token_at
                        .map(|first| first.saturating_duration_since(started).as_millis() as u64)
                });
                let stats = TurnStats {
                    duration_ms,
                    ttft_ms,
                    output_tokens: estimate_tokens(&self.live_text),
                    tool_calls: self.turn_tool_count,
                    model: self.active_model_label(),
                };
                self.last_turn_stats = Some(stats.clone());
                finished_stats = Some(stats);
                self.sending = false;
                self.turn_started_at = None;
                refresh_messages = true;
            }
            "agent.error" => {
                self.sending = false;
                self.turn_started_at = None;
                let message = event
                    .data
                    .get("message")
                    .and_then(|value| value.as_str())
                    .unwrap_or("erro desconhecido");
                self.notify_toast(format!("O agente falhou: {}", message), cx);
            }
            "approval.requested" | "approval.resolved" => {
                refresh_approval = true;
            }
            other => {
                if other.contains("tool") && self.sending {
                    if other.contains("call") {
                        self.turn_tool_count += 1;
                    }
                    self.tool_events.push(event);
                    const TOOL_EVENTS_LIMIT: usize = 200;
                    if self.tool_events.len() > TOOL_EVENTS_LIMIT {
                        let excess = self.tool_events.len() - TOOL_EVENTS_LIMIT;
                        self.tool_events.drain(..excess);
                    }
                    if self.chat_following {
                        self.chat_scroll.scroll_to_bottom();
                        crate::ui::conversation::scroll_if_following();
                    }
                }
            }
        }

        if refresh_approval {
            let client = self.host.clone();
            let session_id = watched_session.clone();
            let expected_session = watched_session.clone();
            cx.spawn(async move |this, cx| {
                let approval = cx
                    .background_executor()
                    .spawn(async move { client.pending_approval(&session_id).ok().flatten() })
                    .await;
                let _ = this.update(cx, |app, cx| {
                    if app.active_session.as_deref() == Some(expected_session.as_str()) {
                        app.pending_approval = approval;
                        cx.notify();
                    }
                });
            })
            .detach();
        }
        if refresh_messages {
            let client = self.host.clone();
            let session_id = watched_session.clone();
            let expected_session = watched_session;
            let stats_for_msg = finished_stats;
            cx.spawn(async move |this, cx| {
                let (detail, diffs) = cx
                    .background_executor()
                    .spawn(async move {
                        (
                            client.session_detail(&session_id).ok(),
                            client.session_diffs(&session_id).ok(),
                        )
                    })
                    .await;
                let _ = this.update(cx, |app, cx| {
                    if app.active_session.as_deref() == Some(expected_session.as_str()) {
                        if let Some(detail) = detail {
                            let msgs: Vec<HostMessage> = detail
                                .messages
                                .into_iter()
                                .map(|m| HostMessage {
                                    id: m.id,
                                    role: m.role,
                                    text: m.text,
                                    created_at: m.created_at,
                                    blocks: m.blocks,
                                })
                                .collect();
                            if let Some(mut stats) = stats_for_msg
                                && let Some(idx) =
                                    msgs.iter().rposition(|m| m.role == "assistant")
                            {
                                if stats.output_tokens == 0 {
                                    stats.output_tokens = estimate_tokens(&msgs[idx].text);
                                }
                                app.last_turn_stats = Some(stats.clone());
                                app.turn_stats.insert(idx, stats);
                                // Preserva os itens de ferramentas do turno concluído anexados à mensagem.
                                if !app.tool_events.is_empty() {
                                    app.completed_turn_tools.insert(
                                        (expected_session.clone(), idx),
                                        app.tool_events.clone(),
                                    );
                                }
                            }
                            let has_structured_tools = msgs.iter().any(|m| {
                                m.blocks.iter().any(|b| {
                                    matches!(
                                        b,
                                        novidia_host::MessageBlock::ToolCall { .. }
                                            | novidia_host::MessageBlock::ToolResult { .. }
                                    )
                                })
                            });
                            app.messages = msgs;
                            app.live_text.clear();
                            // Só limpa o buffer transitório se os blocos estruturados persistidos já estiverem carregados.
                            if has_structured_tools {
                                app.tool_events.clear();
                            }
                        }
                        if let Some(diffs) = diffs {
                            app.apply_session_diffs_response(diffs);
                        }
                        cx.notify();
                    }
                });
            })
            .detach();
        }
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

    /// Inicia o terminal local no diretório do projeto ativo, com wakeup imediato de saída PTY.
    pub fn start_terminal(&mut self, cx: &mut Context<Self>) {
        if self.terminal.is_some() {
            return;
        }
        let cwd = self.projects.active_workspace();
        let (rows, cols) = self.terminal_size;
        match crate::terminal::spawn_shell_with_size(Some(cwd), rows, cols) {
            Ok(handle) => {
                let mut wake_rx = handle.subscribe_wake();
                self.terminal_wake_gen = self.terminal_wake_gen.wrapping_add(1);
                let wake_gen = self.terminal_wake_gen;
                self.terminal_running = true;
                self.terminal_cursor = (0, 0);
                self.terminal_cursor_visible = true;
                self.terminal = Some(handle);
                cx.spawn(async move |this, cx| {
                    while wake_rx.changed().await.is_ok() {
                        Timer::after(crate::terminal::REFRESH).await;
                        let _ = wake_rx.borrow_and_update();
                        let keep_going = this
                            .update(cx, |app, cx| {
                                if app.terminal_wake_gen != wake_gen {
                                    return false;
                                }
                                app.refresh_terminal(cx);
                                true
                            })
                            .unwrap_or(false);
                        if !keep_going {
                            break;
                        }
                    }
                })
                .detach();
                cx.notify();
            }
            Err(error) => {
                self.notify_toast(format!("Falha ao iniciar o terminal: {}", error), cx);
            }
        }
    }

    /// Reinicia o shell local no workspace atual.
    pub fn restart_terminal(&mut self, cx: &mut Context<Self>) {
        if let Some(terminal) = self.terminal.take() {
            terminal.send(TerminalCommand::Quit);
        }
        self.terminal_wake_gen = self.terminal_wake_gen.wrapping_add(1);
        self.terminal_lines.clear();
        self.terminal_cursor = (0, 0);
        self.terminal_cursor_visible = true;
        self.terminal_running = false;
        self.terminal_draft.clear();
        self.start_terminal(cx);
    }

    /// Redimensiona o PTY do terminal quando o painel muda de tamanho.
    pub fn resize_terminal(&mut self, rows: u16, cols: u16, _cx: &mut Context<Self>) {
        let rows = rows.max(4);
        let cols = cols.max(20);
        if self.terminal_size == (rows, cols) {
            return;
        }
        self.terminal_size = (rows, cols);
        if let Some(terminal) = &self.terminal {
            terminal.resize(rows, cols);
        }
    }

    /// Limpa o buffer visual do terminal e envia Ctrl+L ao shell.
    pub fn clear_terminal(&mut self, cx: &mut Context<Self>) {
        if let Some(terminal) = &self.terminal {
            terminal.send(TerminalCommand::Clear);
        }
        self.terminal_lines.clear();
        self.terminal_cursor = (0, 0);
        cx.notify();
    }

    /// Envia Ctrl+C (SIGINT) ao terminal em execução.
    pub fn interrupt_terminal(&mut self, cx: &mut Context<Self>) {
        if let Some(terminal) = &self.terminal {
            terminal.send(TerminalCommand::Interrupt);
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

    /// Encaminha teclas diretamente para o PTY do terminal (como um terminal real).
    pub fn on_terminal_key(
        &mut self,
        event: &KeyDownEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.terminal.is_none() {
            self.start_terminal(cx);
        }
        let Some(terminal) = &self.terminal else {
            return;
        };

        let key = event.keystroke.key.as_str();
        let modifiers = event.keystroke.modifiers;
        let ctrl = modifiers.control;
        let alt = modifiers.alt;
        let shift = modifiers.shift;

        // Colar da área de transferência: Ctrl+V, Ctrl+Shift+V ou Cmd+V.
        if (ctrl || modifiers.platform) && key.eq_ignore_ascii_case("v") {
            if let Some(item) = cx.read_from_clipboard()
                && let Some(text) = item.text()
                && !text.is_empty()
            {
                let payload = if terminal.bracketed_paste() {
                    format!("\x1b[200~{text}\x1b[201~").into_bytes()
                } else {
                    text.into_bytes()
                };
                terminal.send(TerminalCommand::Bytes(payload));
                cx.stop_propagation();
                cx.notify();
            }
            return;
        }

        let bytes: Option<Vec<u8>> = if ctrl {
            match key {
                "backspace" => Some(b"\x17".to_vec()),
                "h" => Some(b"\x08".to_vec()),
                "c" => Some(b"\x03".to_vec()),
                "d" => Some(b"\x04".to_vec()),
                "l" => {
                    self.clear_terminal(cx);
                    cx.stop_propagation();
                    return;
                }
                "u" => Some(b"\x15".to_vec()),
                "w" => Some(b"\x17".to_vec()),
                "a" => Some(b"\x01".to_vec()),
                "e" => Some(b"\x05".to_vec()),
                "k" => Some(b"\x0b".to_vec()),
                "r" => Some(b"\x12".to_vec()),
                "z" => Some(b"\x1a".to_vec()),
                other if other.len() == 1 => {
                    let b = other.as_bytes()[0].to_ascii_lowercase();
                    if b.is_ascii_lowercase() {
                        Some(vec![b - b'a' + 1])
                    } else {
                        None
                    }
                }
                _ => None,
            }
        } else {
            match key {
                "enter" | "return" => Some(b"\r".to_vec()),
                "backspace" => {
                    if alt {
                        Some(b"\x1b\x7f".to_vec())
                    } else {
                        Some(b"\x7f".to_vec())
                    }
                }
                "delete" => Some(b"\x1b[3~".to_vec()),
                "tab" => {
                    if shift {
                        Some(b"\x1b[Z".to_vec())
                    } else {
                        Some(b"\t".to_vec())
                    }
                }
                "escape" => Some(b"\x1b".to_vec()),
                "up" => Some(b"\x1b[A".to_vec()),
                "down" => Some(b"\x1b[B".to_vec()),
                "right" => Some(b"\x1b[C".to_vec()),
                "left" => Some(b"\x1b[D".to_vec()),
                "home" => Some(b"\x1b[H".to_vec()),
                "end" => Some(b"\x1b[F".to_vec()),
                "pageup" => Some(b"\x1b[5~".to_vec()),
                "pagedown" => Some(b"\x1b[6~".to_vec()),
                "space" => Some(if alt {
                    b"\x1b ".to_vec()
                } else {
                    b" ".to_vec()
                }),
                _ => {
                    if let Some(raw) = event.keystroke.key_char.as_deref()
                        && !raw.is_empty()
                        && !raw.chars().all(|c| c.is_control())
                    {
                        let mut out = Vec::new();
                        if alt {
                            out.push(0x1b);
                        }
                        out.extend_from_slice(raw.as_bytes());
                        Some(out)
                    } else if alt && key.len() == 1 {
                        let mut out = vec![0x1b];
                        out.extend_from_slice(key.as_bytes());
                        Some(out)
                    } else {
                        None
                    }
                }
            }
        };

        if let Some(payload) = bytes {
            terminal.send(TerminalCommand::Bytes(payload));
            cx.stop_propagation();
            cx.notify();
        }
    }

    /// Atualiza as linhas do terminal vindas da thread do processo.
    pub fn refresh_terminal(&mut self, cx: &mut Context<Self>) {
        let Some(terminal) = &self.terminal else {
            return;
        };
        let snapshot = terminal.snapshot_window();
        let lines_changed = snapshot.lines != self.terminal_lines;
        let changed = lines_changed
            || snapshot.cursor != self.terminal_cursor
            || snapshot.cursor_visible != self.terminal_cursor_visible
            || snapshot.running != self.terminal_running;
        if changed {
            let max_off = self.terminal_scroll.max_offset().height;
            let cur_y = self.terminal_scroll.offset().y;
            let at_bottom =
                max_off <= gpui::px(16.) || (cur_y + max_off).abs() <= gpui::px(24.);
            self.terminal_lines = snapshot.lines;
            self.terminal_cursor = snapshot.cursor;
            self.terminal_cursor_visible = snapshot.cursor_visible;
            self.terminal_running = snapshot.running;
            if lines_changed && at_bottom {
                self.terminal_scroll.scroll_to_bottom();
            }
            cx.notify();
        }
        if let Some(notice) = terminal.take_exit_notice() {
            self.notify_toast(notice, cx);
        }
    }

    /// Envia o texto do compositor para a sessão ativa (ou cria uma automaticamente).
    pub fn send_draft(&mut self, cx: &mut Context<Self>) {
        let text = self.draft.trim().to_string();
        if (text.is_empty() && !has_pending_images()) || self.sending {
            return;
        }
        let Some(session) = self.active_session.clone() else {
            self.create_session_and_send(text, cx);
            return;
        };

        let images = take_pending_images();
        self.draft.clear();
        self.live_text.clear();
        self.tool_events.clear();
        self.model_picker_open = false;
        self.mode_picker_open = false;
        self.context_popover_open = false;
        self.sending = true;
        self.chat_following = true;
        self.turn_started_at = Some(Instant::now());
        self.turn_first_token_at = None;
        self.turn_tool_count = 0;
        // Mostra a mensagem imediatamente na timeline antes do round-trip HTTP.
        self.messages.push(HostMessage {
            role: "user".to_string(),
            text: text.clone(),
            ..Default::default()
        });
        if let Some(active) = self.sessions.iter_mut().find(|item| item.id == session)
            && (active.title.trim().is_empty() || active.title == "Nova sessão")
        {
            active.title = derive_session_title(&text);
        }
        self.chat_scroll.scroll_to_bottom();
        crate::ui::conversation::scroll_to_bottom();
        set_session_status(&mut self.sessions, &session, "running");
        self.open_stream(session.clone(), cx);
        cx.notify();

        let client = self.host.clone();
        let send_model = self.selected_model.clone();
        let plan_mode = self.layout.plan_mode;
        cx.spawn(async move |this, cx| {
            let send_client = client.clone();
            let send_session = session.clone();
            let send_text = text.clone();
            let sending_images = images.clone();
            let result = cx
                .background_executor()
                .spawn(async move {
                    send_client.send_message(
                        &send_session,
                        &send_text,
                        send_model.as_deref(),
                        plan_mode,
                        sending_images
                            .iter()
                            .map(|image| image.attachment())
                            .collect(),
                    )
                })
                .await;
            if let Err(error) = result {
                let _ = this.update(cx, |app, cx| {
                    set_session_status(&mut app.sessions, &session, "idle");
                    if app.active_session.as_deref() == Some(session.as_str()) {
                        app.sending = false;
                        app.turn_started_at = None;
                        if app.messages.last().is_some_and(|last| last.role == "user" && last.text == text) {
                            app.messages.pop();
                        }
                    }
                    restore_pending_images(images);
                    if !app.draft.is_empty() && !text.is_empty() {
                        app.draft.insert(0, '\n');
                    }
                    app.draft.insert_str(0, &text);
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
        let root = self.backend.workspace().to_string_lossy().to_string();
        cx.spawn(async move |this, cx| {
            let dir_for_req = dir.clone();
            let result = cx
                .background_executor()
                .spawn(async move {
                    client.workspace_files(dir_for_req.as_deref(), Some(1), Some(&root))
                })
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
        let root = self.backend.workspace().to_string_lossy().to_string();
        cx.spawn(async move |this, cx| {
            let target = path.clone();
            let result = cx
                .background_executor()
                .spawn(async move { client.workspace_file(&target, Some(&root)) })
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
        let root = self.backend.workspace().to_string_lossy().to_string();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { client.workspace_search(&query, None, Some(60), Some(&root)) })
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
        if self.shortcuts_open && !self.shortcuts_closing {
            self.shortcuts_search.clear();
            self.close_shortcuts_dialog(cx);
        } else {
            self.shortcuts_open = true;
            self.shortcuts_closing = false;
            self.model_picker_open = false;
            self.shortcuts_search.clear();
            self.shortcuts_search_focus.focus(window);
            cx.notify();
        }
    }
}

impl Render for Playground {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let viewport = window.viewport_size();
        let width = f32::from(viewport.width);
        let height = f32::from(viewport.height);
        if (self.layout.viewport_width - width).abs() > 1.0 {
            self.layout.set_viewport_width(width);
        }
        if self.layout.rightbar_shown && self.rightbar_tab == RightbarTab::Terminal {
            let cols_layout = crate::ui::shell::columns(self);
            let panel_w = if self.layout.rightbar_fullscreen {
                width
            } else if cols_layout.rightbar > 0.0 {
                cols_layout.rightbar
            } else {
                (width - 36.0).clamp(280.0, 440.0)
            };
            let inner_w = (panel_w - 56.0).max(160.0);
            let inner_h = (height - 148.0).max(120.0);
            let term_cols = (inner_w / 7.8).floor().clamp(24.0, 240.0) as u16;
            let term_rows = (inner_h / 18.0).floor().clamp(8.0, 120.0) as u16;
            self.resize_terminal(term_rows, term_cols, cx);
        }
        self.sync_chat_scroll_follow();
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
            if self.onboarding_open {
                self.close_onboarding(true, cx);
                cx.stop_propagation();
            } else if self.projects_open {
                self.close_projects_dialog(cx);
                cx.stop_propagation();
            } else if self.shortcuts_open {
                self.shortcuts_search.clear();
                self.close_shortcuts_dialog(cx);
                cx.stop_propagation();
            } else if self.context_popover_open {
                self.context_popover_open = false;
                cx.stop_propagation();
                cx.notify();
            } else if self.mode_picker_open {
                self.mode_picker_open = false;
                cx.stop_propagation();
                cx.notify();
            } else if self.model_picker_open {
                self.model_picker_open = false;
                cx.stop_propagation();
                cx.notify();
            } else if crate::ui::composer::close_image_preview() {
                cx.stop_propagation();
                cx.notify();
            } else if self.sidebar_menu.is_some() {
                self.sidebar_menu = None;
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
    fn agent_events_update_only_the_session_identified_by_the_host() {
        let mut sessions = ["background", "open"].map(|id| HostSession {
            id: id.to_string(),
            status: "idle".to_string(),
            ..Default::default()
        });
        for (kind, status) in [
            ("agent.started", "running"),
            ("agent.done", "idle"),
            ("agent.started", "running"),
            ("agent.error", "failed"),
            ("session.cancelled", "idle"),
        ] {
            set_session_status(
                &mut sessions,
                "background",
                session_status_from_agent_event(kind).expect("evento de ciclo de vida"),
            );
            assert_eq!(sessions[0].status, status);
            assert_eq!(sessions[1].status, "idle");
        }
        assert_eq!(session_status_from_agent_event("assistant.delta"), None);
    }

    #[test]
    fn derive_session_title_cleans_and_truncates() {
        assert_eq!(derive_session_title("   \n  "), "Nova sessão");
        assert_eq!(
            derive_session_title("# Corrigir bug no terminal\nmais detalhes"),
            "Corrigir bug no terminal"
        );
        let long = "Implementar suporte completo para agendamento de tarefas e instalação de skills";
        let derived = derive_session_title(long);
        assert!(derived.ends_with('…'));
        assert!(derived.chars().count() <= 43);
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
        assert_eq!(Section::Proxy.label(), "Backend");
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
