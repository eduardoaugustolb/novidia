//! Port de `tui/src/tui.ts` (caminho pi/alt-screen, o caminho vivo):
//! `IvvoTui` com layout em alt-screen, listener de input, eventos SSE em
//! tempo real, aprovação, pickers de modelo/sessão e paste de clipboard.
//!
//! O caminho legado de terminal cru (drawPrompt) não é portado: no TS ele só
//! é alcançável pelo picker de modelo, cuja máquina de estados é reproduzida
//! aqui diretamente (ver legacy.rs para o MultilineInputState portado).

use crate::backend_client::{
    ApprovalDecision, ApprovalMode, FileDiffEntry, ModelCatalogItem, IvvoBackendClient,
    PendingApproval, SessionDetail, SessionSummary, SkillCommandInfo, SseConnectionStatus, SseOut,
};
use crate::clipboard::{
    read_clipboard, ClipboardContent, ClipboardFormat, MAX_CLIPBOARD_IMAGE_BYTES,
};
use crate::commands::{execute_slash_command, SlashCommandContext};
use crate::format::{
    format_approval_prompt, format_model_label, format_tool_call_card, format_tool_result_card,
    format_turn_diff_summary, render_markdown, MakeStyle,
};
use crate::home::{
    render_composer_hints, render_model_picker, render_status_header, HomeScreenState, HomeView,
    StatusHeaderData,
};
use crate::legacy::ParsedKey;
use crate::palette;
use crate::pi_tui::autocomplete::{
    AutocompleteProvider, CombinedAutocompleteProvider, SlashCommand as AcSlashCommand,
};
use crate::pi_tui::components::box_component::{
    BorderSides, BorderStyle, BoxComponent, BoxOptions, BoxPadding,
};
use crate::pi_tui::components::editor::{Editor, EditorOptions, EditorTheme};
use crate::pi_tui::components::h_stack::HStack;
use crate::pi_tui::components::loader::Loader;
use crate::pi_tui::components::mouse_region::MouseRegion;
use crate::pi_tui::components::scroll_view::{
    FollowMode, ScrollView, ScrollViewOptions, ScrollbarMode,
};
use crate::pi_tui::components::select_list::{
    SelectItem, SelectList, SelectListLayoutOptions, SelectListTheme,
};
use crate::pi_tui::components::stack::{
    Basis, StackAlign, StackEntry, StackEntryOptions, StackOptions,
};
use crate::pi_tui::components::text::Text;
use crate::pi_tui::components::v_stack::VStack;
use crate::pi_tui::keybindings::KeybindingsManager;
use crate::pi_tui::keys::{is_key_release, matches_key};
use crate::pi_tui::terminal::{terminal_size, ProcessTerminal};
use crate::pi_tui::tui::{
    Component, Container, InputContext, InputListenerResult, RenderFlags, Shared, TuiMouseButton,
    TuiMouseEvent, TuiMouseEventResult, TuiMouseEventType,
};
use crate::pi_tui::tui_alt_screen::{TuiAltScreen, TuiAltScreenOptions};
use crate::workspace_preferences::WorkspacePreferences;
use serde_json::Value;
use std::cell::RefCell;
use std::collections::VecDeque;
use std::path::Path;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::sync::Arc;
use std::time::{Duration, Instant};

pub const PNG_MAGIC: [u8; 8] = [0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A];

pub struct MarkdownText {
    text: String,
    color: bool,
}

impl MarkdownText {
    pub fn new(text: &str, color: bool) -> Self {
        Self {
            text: text.to_string(),
            color,
        }
    }
    pub fn set_text(&mut self, text: &str) {
        self.text = text.to_string();
    }
}

impl Component for MarkdownText {
    fn render(&mut self, width: usize) -> Vec<String> {
        render_markdown(&self.text, self.color, width)
    }
    fn invalidate(&mut self) {}
}

pub struct ToolCallGroup {
    header: Rc<RefCell<Text>>,
    details: Rc<RefCell<Container>>,
    pub expanded: bool,
    calls: usize,
    results: usize,
    color: bool,
    redraw: Rc<dyn Fn()>,
}

impl ToolCallGroup {
    pub fn new(color: bool, redraw: Rc<dyn Fn()>) -> Rc<RefCell<Self>> {
        let header = Rc::new(RefCell::new(Text::new("", 0, 0)));
        let group = Rc::new(RefCell::new(Self {
            header: header.clone(),
            details: Rc::new(RefCell::new(Container::new())),
            expanded: false,
            calls: 0,
            results: 0,
            color,
            redraw,
        }));
        group.borrow_mut().update_header();
        group
    }

    pub fn append(&mut self, card: &str, kind: &str) {
        if kind == "call" {
            self.calls += 1;
        } else {
            self.results += 1;
        }
        self.details
            .borrow_mut()
            .add_child(Box::new(Shared(Rc::new(RefCell::new(Text::new(
                card, 1, 0,
            ))))));
        self.update_header();
    }

    pub fn set_expanded(&mut self, expanded: bool) {
        if self.expanded == expanded {
            return;
        }
        self.expanded = expanded;
        self.update_header();
        (self.redraw)();
    }

    fn update_header(&mut self) {
        let count = if self.calls > 0 {
            self.calls
        } else {
            self.results
        };
        let label = if self.calls > 0 {
            "tool call"
        } else {
            "tool result"
        };
        let text = format!(
            "{} {} {}{}",
            if self.expanded { "▾" } else { "▸" },
            count,
            label,
            if count == 1 { "" } else { "s" }
        );
        self.header
            .borrow_mut()
            .set_text(&palette::fg("muted", &text, self.color));
    }
}

impl Component for ToolCallGroup {
    fn render(&mut self, width: usize) -> Vec<String> {
        let mut lines = self.header.borrow_mut().render(width);
        if self.expanded {
            lines.extend(self.details.borrow_mut().render(width));
        }
        lines
    }

    fn handle_mouse(&mut self, event: &TuiMouseEvent) -> Option<TuiMouseEventResult> {
        // O MouseRegion sobre o header alterna a expansão; o dispatch normal
        // do alt-screen entrega eventos ao grupo (box de layout do grupo).
        // Tratamos clique/press esquerdo no header aqui.
        if event.button == TuiMouseButton::Left && event.y == 0 {
            if event.typ == TuiMouseEventType::Click {
                let next = !self.expanded;
                self.set_expanded(next);
            }
            if event.typ == TuiMouseEventType::Press || event.typ == TuiMouseEventType::Click {
                return Some(TuiMouseEventResult {
                    handled: true,
                    render: Some(true),
                    ..Default::default()
                });
            }
        }
        None
    }

    fn children_mut(&mut self) -> Vec<&mut dyn Component> {
        vec![]
    }

    fn tick(&mut self, _now: Instant, _ctx: &InputContext) -> bool {
        false
    }
}

#[derive(Default)]
struct TurnActivity {
    phase: Option<&'static str>,
    tools: Vec<(String, &'static str)>,
}

impl TurnActivity {
    fn label(&self) -> &'static str {
        self.tools
            .last()
            .map(|tool| tool.1)
            .or(self.phase)
            .unwrap_or("Requesting...")
    }

    fn update(&mut self, event: &str, data: &serde_json::Map<String, Value>) {
        let id = || {
            data.get("id")
                .or_else(|| data.get("callId"))
                .and_then(Value::as_str)
                .unwrap_or("")
        };
        match event {
            "agent.started" | "assistant.reasoning" => self.phase = Some("Thinking..."),
            "assistant.delta" => self.phase = Some("Working..."),
            "tool.called" => {
                let name = data
                    .get("name")
                    .or_else(|| data.get("tool"))
                    .and_then(Value::as_str)
                    .unwrap_or("");
                let label = match name {
                    "delegate" | "subagent_wait" | "spawn_agent" | "wait_agent" | "subagent"
                    | "agent" => "Waiting for subagent...",
                    _ if name.starts_with("mcp__") => "Waiting for MCP...",
                    _ => "Waiting for tool...",
                };
                self.tools.push((id().to_owned(), label));
            }
            "tool.result" => {
                if let Some(index) = self.tools.iter().position(|tool| tool.0 == id()) {
                    self.tools.remove(index);
                }
                self.phase = Some("Working...");
            }
            "agent.done" | "agent.finished" | "assistant.done" | "agent.error" => {
                *self = Self::default()
            }
            _ => {}
        }
    }
}

#[derive(Debug, Clone)]
struct PendingTurn {
    session_id: String,
    text: String,
    saw_answer: bool,
    reconciling: bool,
}

enum AppAction {
    Submit(String),
    Approval(ApprovalDecision),
    Print(String),
    PrintError(String),
    SetModel(String),
    SetApprovalMode(ApprovalMode),
    SetPlanMode(bool),
    SetGoal(Option<String>),
    SetSession(Box<SessionDetail>),
    OpenSessionPicker(Vec<SessionSummary>),
    OpenModelPicker,
    QuitApp,
    SessionSent,
    AdoptSkills(Vec<SkillCommandInfo>, String),
    SessionSelect { value: String, generation: u64 },
    SessionPickerCancel { generation: u64 },
}

struct SessionPickerState {
    view: Rc<RefCell<Container>>,
    list: Rc<RefCell<SelectList>>,
    generation: u64,
}

pub type ReadClipboardFn = Rc<dyn Fn(ClipboardFormat) -> Result<Option<ClipboardContent>, String>>;

pub type BuiltComponents = (
    Rc<RefCell<Editor>>,
    Rc<RefCell<Container>>,
    Rc<RefCell<Container>>,
    Rc<RefCell<Container>>,
    Rc<RefCell<Text>>,
    Rc<RefCell<Text>>,
    Rc<RefCell<ScrollView>>,
    Rc<RefCell<Container>>,
);

pub struct IvvoTuiOptions {
    pub client: Arc<IvvoBackendClient>,
    pub session: SessionDetail,
    pub cwd: String,
    pub model: String,
    pub approval_mode: ApprovalMode,
    pub models: Vec<ModelCatalogItem>,
    pub git_branch: Option<String>,
    pub plan_mode: bool,
    pub goal: Option<String>,
    pub on_preferences_changed: Option<Rc<dyn Fn(WorkspacePreferences)>>,
    pub read_clipboard: Option<ReadClipboardFn>,
}

struct AppInner {
    weak_self: std::rc::Weak<RefCell<AppInner>>,
    client: Arc<IvvoBackendClient>,
    cwd: String,
    session: SessionDetail,
    model: String,
    approval_mode: ApprovalMode,
    models: Vec<ModelCatalogItem>,
    git_branch: Option<String>,
    plan_mode: bool,
    goal: Option<String>,
    on_preferences_changed: Option<Rc<dyn Fn(WorkspacePreferences)>>,
    read_clipboard: ReadClipboardFn,
    color: bool,
    kb: Rc<KeybindingsManager>,

    sse_status: SseConnectionStatus,
    sse_reconnect_pending: bool,
    sse_rx: Option<mpsc::Receiver<SseOut>>,
    session_name_rx: Option<mpsc::Receiver<SessionSummary>>,
    subscription: Option<crate::backend_client::EventSubscription>,
    running: bool,
    /// Último turno terminou interrompido (cancelado/erro): Ctrl+R reenvia.
    turn_resumable: bool,
    pending_turn: Option<PendingTurn>,
    activity: TurnActivity,
    streaming_assistant_text: String,
    turn_diffs: Vec<FileDiffEntry>,
    pending_approval: Option<PendingApproval>,
    submitting_approval_id: Option<String>,
    draft_images: Vec<Vec<u8>>,
    clipboard_read_in_flight: bool,
    skills: Vec<SkillCommandInfo>,

    session_picker: Option<SessionPickerState>,
    subagents: Rc<RefCell<crate::subagents::Panel>>,
    picker_generation: u64,
    session_opening: bool,
    model_picker_open: bool,
    model_picker_index: usize,

    closed: bool,
    quit_flag: Arc<AtomicBool>,
    render_flags: Rc<RenderFlags>,
    actions: Rc<RefCell<VecDeque<AppAction>>>,

    // Componentes (handles)
    editor: Option<Rc<RefCell<Editor>>>,
    transcript: Option<Rc<RefCell<Container>>>,
    history_container: Option<Rc<RefCell<Container>>>,
    home: Option<Rc<RefCell<HomeView>>>,
    status_slot: Option<Rc<RefCell<Container>>>,
    scroll: Option<Rc<RefCell<ScrollView>>>,
    loader: Option<Rc<RefCell<Loader>>>,
    status_bar: Option<Rc<RefCell<Text>>>,
    composer_hints: Option<Rc<RefCell<Text>>>,
    composer_box: Option<Rc<RefCell<BoxComponent>>>,
    approval_box: Option<Rc<RefCell<BoxComponent>>>,
    approval_text: Option<Rc<RefCell<Text>>>,
    composer_slot: Option<Rc<RefCell<Container>>>,
    model_picker_text: Option<Rc<RefCell<Text>>>,
    assistant_text: Option<Rc<RefCell<MarkdownText>>>,
    tool_groups: Vec<Rc<RefCell<ToolCallGroup>>>,
    last_tool_group: Option<Rc<RefCell<ToolCallGroup>>>,
    last_was_tool_group: bool,

    home_state_cache: Rc<RefCell<HomeScreenState>>,
    reduced_motion: bool,
    notice_at: Option<Instant>,
    notice_done: bool,
    shine_frame: usize,
    shine_next_at: Option<Instant>,
    shine_column: Option<usize>,
}

#[derive(Clone)]
pub struct IvvoTui {
    inner: Rc<RefCell<AppInner>>,
}

impl IvvoTui {
    pub fn clone_handle(&self) -> Self {
        Self {
            inner: self.inner.clone(),
        }
    }

    pub fn quit_flag(&self) -> Arc<AtomicBool> {
        self.inner.borrow().quit_flag.clone()
    }
}

fn compute_color() -> bool {
    match std::env::var("NO_COLOR") {
        Ok(v) if !v.is_empty() => false,
        _ => palette::is_stdout_tty(),
    }
}

fn detect_git_branch(cwd: &str) -> Option<String> {
    let mut child = std::process::Command::new("git")
        .args(["rev-parse", "--abbrev-ref", "HEAD"])
        .current_dir(cwd)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .spawn()
        .ok()?;
    let deadline = Instant::now() + Duration::from_millis(1500);
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    return None;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            Err(_) => return None,
        }
    }
    let mut out = String::new();
    if let Some(mut stdout) = child.stdout.take() {
        use std::io::Read;
        let _ = stdout.read_to_string(&mut out);
    }
    let trimmed = out.trim().to_string();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed)
    }
}

fn which(cmd: &str) -> Option<std::path::PathBuf> {
    let path_var = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path_var) {
        let candidate = dir.join(cmd);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

impl IvvoTui {
    pub fn new(options: IvvoTuiOptions) -> Self {
        let session = options.session.clone();
        let pending_approval = session.pending_approval.clone();
        let running = session.state == "running" || session.state == "waiting_approval";
        let models = if options.models.is_empty() {
            crate::backend_client::default_models()
        } else {
            options.models.clone()
        };
        let goal = options.goal.filter(|g| !g.trim().is_empty());
        let reduced_motion = matches!(std::env::var("NO_MOTION").as_deref(), Ok("1") | Ok("true"))
            || (std::env::var("CI").as_deref() == Ok("true") && !palette::is_stdout_tty());
        let home_state_cache = Rc::new(RefCell::new(HomeScreenState {
            cwd: options.cwd.clone(),
            git_branch: options.git_branch.clone(),
            session_id: session.id.clone(),
            model: options.model.clone(),
            approval_mode: options.approval_mode,
            backend_url: options.client.base_url.clone(),
        }));
        let inner = AppInner {
            weak_self: std::rc::Weak::new(),
            client: options.client.clone(),
            cwd: options.cwd.clone(),
            session,
            model: options.model.clone(),
            approval_mode: options.approval_mode,
            models,
            git_branch: options.git_branch,
            plan_mode: options.plan_mode,
            goal,
            on_preferences_changed: options.on_preferences_changed,
            read_clipboard: options
                .read_clipboard
                .unwrap_or_else(|| Rc::new(read_clipboard)),
            color: compute_color(),
            kb: Rc::new(KeybindingsManager::new()),
            sse_status: SseConnectionStatus::Connecting,
            sse_reconnect_pending: false,
            sse_rx: None,
            session_name_rx: None,
            subscription: None,
            running,
            turn_resumable: false,
            pending_turn: None,
            activity: TurnActivity::default(),
            streaming_assistant_text: String::new(),
            turn_diffs: Vec::new(),
            pending_approval,
            submitting_approval_id: None,
            draft_images: Vec::new(),
            clipboard_read_in_flight: false,
            skills: Vec::new(),
            session_picker: None,
            subagents: Rc::new(RefCell::new(crate::subagents::Panel::default())),
            picker_generation: 0,
            session_opening: false,
            model_picker_open: false,
            model_picker_index: 0,
            closed: false,
            quit_flag: Arc::new(AtomicBool::new(false)),
            render_flags: Rc::new(RenderFlags::default()),
            actions: Rc::new(RefCell::new(VecDeque::new())),
            editor: None,
            transcript: None,
            history_container: None,
            home: None,
            status_slot: None,
            scroll: None,
            loader: None,
            status_bar: None,
            composer_hints: None,
            composer_box: None,
            approval_box: None,
            approval_text: None,
            composer_slot: None,
            model_picker_text: None,
            assistant_text: None,
            tool_groups: Vec::new(),
            last_tool_group: None,
            last_was_tool_group: false,
            home_state_cache,
            reduced_motion,
            notice_at: None,
            notice_done: false,
            shine_frame: "Ivvo".len(),
            shine_next_at: None,
            shine_column: None,
        };
        let rc = Rc::new(RefCell::new(inner));
        rc.borrow_mut().weak_self = Rc::downgrade(&rc);
        Self { inner: rc }
    }

    pub fn close(&self) {
        let mut inner = self.inner.borrow_mut();
        if inner.closed {
            return;
        }
        inner.closed = true;
        if let Some(home) = &inner.home {
            home.borrow_mut().stop();
        }
        if let Some(loader) = &inner.loader {
            loader.borrow_mut().stop();
        }
        if let Some(sub) = &inner.subscription {
            sub.close();
        }
        inner.quit_flag.store(true, Ordering::Relaxed);
    }

    pub fn resume_state(&self) -> (String, String, bool, Option<String>) {
        let inner = self.inner.borrow();
        (
            inner.session.id.clone(),
            inner.model.clone(),
            inner.plan_mode,
            inner.goal.clone(),
        )
    }

    pub fn run(&mut self) {
        // 1) git branch
        {
            let mut inner = self.inner.borrow_mut();
            if inner.git_branch.is_none() {
                let cwd = inner.cwd.clone();
                inner.git_branch = detect_git_branch(&cwd);
            }
        }
        // 2) aprovações existentes
        {
            let mut inner = self.inner.borrow_mut();
            if inner.closed {
                return;
            }
            let approvals = inner.client.list_approvals().unwrap_or_default();
            if inner.pending_approval.is_none() {
                let sid = inner.session.id.clone();
                inner.pending_approval = approvals
                    .into_iter()
                    .find(|a| a.session_id.as_deref() == Some(sid.as_str()));
            }
        }
        // 3) SSE antes da UI
        {
            let mut inner = self.inner.borrow_mut();
            let (tx, rx) = mpsc::channel::<SseOut>();
            let sub = inner.client.subscribe_events(tx);
            inner.subscription = Some(sub);
            inner.sse_rx = Some(rx);
        }

        let weak = Rc::downgrade(&self.inner);
        let kb = self.inner.borrow().kb.clone();
        let flags = self.inner.borrow().render_flags.clone();
        let quit_flag = self.inner.borrow().quit_flag.clone();
        let color_now = self.inner.borrow().color;

        let terminal = ProcessTerminal::new();
        let mut alt = TuiAltScreen::new(
            Box::new(terminal),
            kb.clone(),
            TuiAltScreenOptions {
                scroll_to_end_indicator: Some(Rc::new(move || {
                    palette::fg("accent", "↓ Latest · Alt+B / Esc", color_now)
                })),
                ..Default::default()
            },
        );
        // Flags do alt-screen são as mesmas do app (loop drena ambas).
        alt.core.render_flags = flags.clone();
        alt.set_quit_flag(quit_flag.clone());
        {
            let weak_tick = weak.clone();
            alt.set_tick_callback(Rc::new(move || {
                if let Some(inner_rc) = weak_tick.upgrade() {
                    inner_rc.borrow_mut().drain_queues(Instant::now());
                }
            }));
        }

        // Componentes.
        let (
            editor_rc,
            transcript_rc,
            history_rc,
            status_slot_rc,
            status_bar_rc,
            hints_rc,
            scroll_rc,
            composer_slot_rc,
        ) = self.build_components(&weak);
        let _ = &composer_slot_rc;

        // Listener de input (prioridade do app, após o viewport do alt-screen).
        {
            let weak_listener = weak.clone();
            let listener_flags = flags.clone();
            let listener_quit = quit_flag.clone();
            alt.add_input_listener(Rc::new(move |data: &str| {
                let Some(inner_rc) = weak_listener.upgrade() else {
                    return InputListenerResult::Pass;
                };
                let mut inner = inner_rc.borrow_mut();
                inner.handle_pi_key(data, &listener_flags, &listener_quit)
            }));
        }

        // Layout.
        {
            let mut inner = self.inner.borrow_mut();
            inner.sync_autocomplete();
            inner.refresh_skills();
            let has_messages = !inner.session.messages.is_empty();
            if has_messages {
                let session = inner.session.clone();
                inner.reset_conversation_view(session);
                if let Some(scroll) = &inner.scroll {
                    scroll.borrow_mut().scroll_to_end();
                }
            }
            let root = inner.build_layout_root();
            alt.set_layout_root(root);
            if let Some(editor) = &inner.editor {
                let editor_id = Shared::id_of(editor);
                alt.set_focus(Some(editor_id));
            }
            inner.sync_pi_status();
        }

        // Shine do brand.
        {
            let mut inner = self.inner.borrow_mut();
            if inner.color && !inner.reduced_motion {
                inner.shine_next_at = Some(Instant::now() + Duration::from_millis(100));
            }
        }

        // Aviso de update agendado (fetch assíncrono do TS resolve após a
        // primeira pintura; aqui o drain imprime no loop principal).
        {
            let mut inner = self.inner.borrow_mut();
            inner.notice_at = Some(Instant::now() + Duration::from_millis(300));
        }

        let _ = (
            editor_rc,
            transcript_rc,
            history_rc,
            status_slot_rc,
            status_bar_rc,
            hints_rc,
            scroll_rc,
        );
        alt.run();
    }

    fn build_components(&mut self, weak: &std::rc::Weak<RefCell<AppInner>>) -> BuiltComponents {
        let color = self.inner.borrow().color;
        let flags = self.inner.borrow().render_flags.clone();
        let actions_q = self.inner.borrow().actions.clone();

        // Editor
        let accent_fn: crate::pi_tui::components::ThemeFn = {
            let c = color;
            Rc::new(move |t: &str| palette::fg("accent", t, c))
        };
        let placeholder_fn: crate::pi_tui::components::ThemeFn = {
            let c = color;
            Rc::new(move |t: &str| palette::dim(&palette::fg("dim", t, c), c))
        };
        let dim_fn = |c: bool| -> crate::pi_tui::components::ThemeFn {
            Rc::new(move |t: &str| palette::dim(t, c))
        };
        let theme = EditorTheme {
            border_color: accent_fn,
            select_list: SelectListTheme {
                selected_prefix: Rc::new(move |t: &str| palette::fg("accent", t, color)),
                selected_text: Rc::new(move |t: &str| palette::bold(t, color)),
                description: dim_fn(color),
                scroll_info: dim_fn(color),
                no_match: dim_fn(color),
            },
            placeholder_color: placeholder_fn,
        };
        let borderless_color = color;
        let mut editor = Editor::new(
            theme,
            EditorOptions {
                borderless: true,
                placeholder: "Ask anything — / comandos · @ arquivos".to_string(),
                ..Default::default()
            },
        );
        let _ = borderless_color;
        editor.set_rows_provider(Rc::new(|| terminal_size().1.max(1)));
        {
            let flags_req = flags.clone();
            editor.set_request_render(Rc::new(move |force: bool| flags_req.request(force)));
        }
        {
            let q_submit = actions_q.clone();
            editor.on_submit = Some(Rc::new(move |text: String| {
                q_submit.borrow_mut().push_back(AppAction::Submit(text));
            }));
        }
        let editor_rc = Rc::new(RefCell::new(editor));

        let transcript_rc = Rc::new(RefCell::new(Container::new()));
        let history_rc = Rc::new(RefCell::new(Container::new()));
        let status_slot_rc = Rc::new(RefCell::new(Container::new()));
        let status_bar_rc = Rc::new(RefCell::new(Text::new("", 0, 0)));
        let hints_rc = Rc::new(RefCell::new(Text::new("", 0, 0)));

        // Home
        let home_cache = self.inner.borrow().home_state_cache.clone();
        let get_state: Rc<dyn Fn() -> HomeScreenState> =
            Rc::new(move || home_cache.borrow().clone());
        let home_rc = Rc::new(RefCell::new(HomeView::new(
            get_state,
            Rc::new(|| terminal_size().1),
            color,
            self.inner.borrow().reduced_motion,
        )));

        // ScrollView primário sobre o histórico (home + transcript).
        let scroll_view = ScrollView::new(
            Box::new(Shared(history_rc.clone())),
            ScrollViewOptions {
                follow: FollowMode::End,
                primary: true,
                scrollbar: ScrollbarMode::Auto,
                ..Default::default()
            },
        );
        let scroll_rc = Rc::new(RefCell::new(scroll_view));

        // Caixa do composer (borda avalia running a cada render).
        let weak_border = weak.clone();
        let border_color: crate::pi_tui::components::ThemeFn = Rc::new(move |t: &str| {
            let (running, c) = weak_border
                .upgrade()
                .and_then(|rc| {
                    rc.try_borrow()
                        .ok()
                        .map(|inner| (inner.running, inner.color))
                })
                .unwrap_or((false, color));
            palette::fg(if running { "accent" } else { "border" }, t, c)
        });
        let mut composer_box = BoxComponent::new(BoxOptions {
            border: BorderSides::all(),
            border_style: BorderStyle::Rounded,
            border_color,
            padding: BoxPadding {
                top: 0,
                right: 1,
                bottom: 0,
                left: 1,
            },
            ..Default::default()
        });
        composer_box.add_child(Box::new(Shared(editor_rc.clone())));
        composer_box.add_child(Box::new(Shared(hints_rc.clone())));
        let composer_box_rc = Rc::new(RefCell::new(composer_box));

        // Caixa de aprovação.
        let approval_text_rc = Rc::new(RefCell::new(Text::new("", 0, 0)));
        let mut approval_box = BoxComponent::new(BoxOptions {
            border: BorderSides::all(),
            border_style: BorderStyle::Rounded,
            border_color: {
                let c = color;
                Rc::new(move |t: &str| palette::fg("warning", t, c))
            },
            padding: BoxPadding {
                top: 0,
                right: 1,
                bottom: 0,
                left: 1,
            },
            ..Default::default()
        });
        approval_box.add_child(Box::new(Shared(approval_text_rc.clone())));
        let action_entries: Vec<StackEntry> = [
            ("y", "Approve once", "success", ApprovalDecision::Approve),
            (
                "a",
                "Allow for session",
                "info",
                ApprovalDecision::AllowSession,
            ),
            ("n", "Deny", "error", ApprovalDecision::Deny),
        ]
        .iter()
        .map(|(key, label, token, decision)| {
            let shortcut = format!(
                "{} {}",
                palette::bold(&palette::fg(token, &format!("[{}]", key), color), color),
                label
            );
            let text_rc = Rc::new(RefCell::new(Text::new(&shortcut, 0, 0)));
            let q_click = actions_q.clone();
            let decision_copy = *decision;
            let handler: crate::pi_tui::components::mouse_region::MouseRegionHandler =
                Rc::new(move |event: &TuiMouseEvent| {
                    if event.button == TuiMouseButton::Left && event.typ == TuiMouseEventType::Click
                    {
                        q_click
                            .borrow_mut()
                            .push_back(AppAction::Approval(decision_copy));
                    }
                    if event.button == TuiMouseButton::Left
                        && matches!(
                            event.typ,
                            TuiMouseEventType::Press | TuiMouseEventType::Click
                        )
                    {
                        Some(TuiMouseEventResult {
                            handled: true,
                            render: Some(true),
                            ..Default::default()
                        })
                    } else {
                        None
                    }
                });
            let region = MouseRegion::new(Box::new(Shared(text_rc)), handler);
            StackEntry::new(
                Box::new(region),
                StackEntryOptions {
                    basis: Basis::Size((label.chars().count() + 4) as f64),
                    ..Default::default()
                },
            )
        })
        .collect();
        let approval_actions = HStack::new(
            action_entries,
            StackOptions {
                gap: 2,
                align: StackAlign::Stretch,
            },
        );
        approval_box.add_child(Box::new(approval_actions));
        let approval_box_rc = Rc::new(RefCell::new(approval_box));

        let model_picker_text_rc = Rc::new(RefCell::new(Text::new("", 0, 0)));
        let composer_slot_rc = Rc::new(RefCell::new(Container::new()));

        {
            let mut inner = self.inner.borrow_mut();
            inner.editor = Some(editor_rc.clone());
            inner.transcript = Some(transcript_rc.clone());
            inner.history_container = Some(history_rc.clone());
            inner.home = Some(home_rc.clone());
            inner.status_slot = Some(status_slot_rc.clone());
            inner.scroll = Some(scroll_rc.clone());
            inner.status_bar = Some(status_bar_rc.clone());
            inner.composer_hints = Some(hints_rc.clone());
            inner.composer_box = Some(composer_box_rc);
            inner.approval_box = Some(approval_box_rc.clone());
            inner.approval_text = Some(approval_text_rc);
            inner.composer_slot = Some(composer_slot_rc.clone());
            inner.model_picker_text = Some(model_picker_text_rc);
            // Histórico inicial: [home, transcript]
            let mut hist = inner.history_container.as_ref().unwrap().borrow_mut();
            hist.add_child(Box::new(Shared(home_rc)));
            hist.add_child(Box::new(Shared(transcript_rc.clone())));
        }
        (
            editor_rc,
            transcript_rc,
            history_rc,
            status_slot_rc,
            status_bar_rc,
            hints_rc,
            scroll_rc,
            composer_slot_rc,
        )
    }
}

impl AppInner {
    fn build_layout_root(&mut self) -> Box<dyn Component> {
        let scroll_entry = StackEntry::new(
            Box::new(Shared(self.scroll.clone().unwrap())),
            StackEntryOptions {
                basis: Basis::Size(0.0),
                grow: 1.0,
                shrink: 1.0,
                min_size: 1,
                ..Default::default()
            },
        );
        let dock = VStack::new(
            vec![
                StackEntry::new(
                    Box::new(Shared(self.status_slot.clone().unwrap())),
                    StackEntryOptions {
                        shrink: 1.0,
                        min_size: 0,
                        ..Default::default()
                    },
                ),
                StackEntry::new(
                    Box::new(Shared(self.composer_slot.clone().unwrap())),
                    StackEntryOptions {
                        shrink: 1.0,
                        min_size: 1,
                        ..Default::default()
                    },
                ),
                StackEntry::new(
                    Box::new(Shared(self.status_bar.clone().unwrap())),
                    StackEntryOptions {
                        shrink: 0.0,
                        ..Default::default()
                    },
                ),
            ],
            StackOptions::default(),
        );
        let dock_entry = StackEntry::new(
            Box::new(dock),
            StackEntryOptions {
                basis: Basis::Auto,
                grow: 0.0,
                shrink: 1.0,
                min_size: 1,
                ..Default::default()
            },
        );
        Box::new(crate::subagents::Layout {
            chat: Box::new(VStack::new(
                vec![scroll_entry, dock_entry],
                StackOptions::default(),
            )),
            panel: self.subagents.clone(),
            color: self.color,
        })
    }

    fn sync_pi_status(&mut self) {
        {
            let mut cache = self.home_state_cache.borrow_mut();
            cache.cwd = self.cwd.clone();
            cache.git_branch = self.git_branch.clone();
            cache.session_id = self.session.id.clone();
            cache.model = self.model.clone();
            cache.approval_mode = self.approval_mode;
            cache.backend_url = self.client.base_url.clone();
        }
        // Slot do composer por precedência.
        let slot = self.composer_slot.clone().unwrap();
        let mut slot_children;
        {
            let mut s = slot.borrow_mut();
            s.clear();
            slot_children = &mut *s;
            let _ = &mut slot_children;
        }
        if self.pending_approval.is_some() {
            if let (Some(appr), Some(text)) =
                (self.pending_approval.clone(), self.approval_text.clone())
            {
                let prompt = format_approval_prompt(&appr, self.color, false, None);
                text.borrow_mut().set_text(prompt.trim_end_matches('\n'));
            }
            slot.borrow_mut()
                .add_child(Box::new(Shared(self.approval_box.clone().unwrap())));
        } else if self.session_picker.is_some() {
            let view = self.session_picker.as_ref().unwrap().view.clone();
            slot.borrow_mut().add_child(Box::new(Shared(view)));
        } else if self.model_picker_open {
            if let Some(text) = &self.model_picker_text {
                let max_visible = (terminal_size().1 as i32 - 5).clamp(1, 9) as usize;
                let lines = render_model_picker(
                    &self.models,
                    self.model_picker_index,
                    &self.model,
                    self.color,
                    max_visible,
                );
                text.borrow_mut().set_text(&lines.join("\n"));
            }
            slot.borrow_mut()
                .add_child(Box::new(Shared(self.model_picker_text.clone().unwrap())));
        } else {
            slot.borrow_mut()
                .add_child(Box::new(Shared(self.composer_box.clone().unwrap())));
        }

        // Loader no slot de status.
        {
            let loader_active = self.running && self.pending_approval.is_none();
            let slot = self.status_slot.clone().unwrap();
            if loader_active {
                if self.loader.is_none() {
                    let c = self.color;
                    let spinner_fn: crate::pi_tui::components::ThemeFn =
                        Rc::new(move |t: &str| palette::fg("accent", t, c));
                    let msg_fn: crate::pi_tui::components::ThemeFn =
                        Rc::new(move |t: &str| palette::dim(t, c));
                    let flags_req = self.render_flags.clone();
                    let mut loader = Loader::new(
                        Some(Rc::new(move |force: bool| flags_req.request(force))),
                        spinner_fn,
                        msg_fn,
                        "Requesting...",
                        None,
                    );
                    loader.start();
                    self.loader = Some(Rc::new(RefCell::new(loader)));
                }
                let msg = self.activity.label();
                if let Some(loader) = &self.loader {
                    loader.borrow_mut().set_message(msg);
                }
                slot.borrow_mut().clear();
                if let Some(loader) = &self.loader {
                    slot.borrow_mut()
                        .add_child(Box::new(Shared(loader.clone())));
                }
            } else {
                if let Some(loader) = &self.loader {
                    loader.borrow_mut().stop();
                }
                self.loader = None;
                slot.borrow_mut().clear();
            }
        }

        // Foco (aplicado pelo loop do alt-screen via RenderFlags).
        let focus_id: Option<usize> = if self.pending_approval.is_some() || self.model_picker_open {
            None
        } else if let Some(picker) = &self.session_picker {
            Some(Shared::id_of(&picker.list))
        } else {
            self.editor.as_ref().map(Shared::id_of)
        };
        self.render_flags.request_focus(focus_id);
        self.sync_status_header();
        self.render_flags.request(false);
    }

    fn sync_status_header(&mut self) {
        let (cols, _) = terminal_size();
        let project_name = Path::new(&self.cwd)
            .file_name()
            .map(|s| s.to_string_lossy().into_owned())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| self.cwd.clone());
        let header = render_status_header(&StatusHeaderData {
            project_name,
            git_branch: self.git_branch.clone(),
            model: self.model.clone(),
            approval_mode: self.approval_mode,
            sse_status: self.sse_status,
            running: self.running,
            plan_mode: self.plan_mode,
            color: Some(self.color),
            shine_column: self.shine_column,
            width: Some(cols),
        });
        if let Some(bar) = &self.status_bar {
            bar.borrow_mut().set_text(&header);
        }
        if let Some(hints) = &self.composer_hints {
            let text = render_composer_hints(&crate::home::ComposerHintsOptions {
                model: self.model.clone(),
                approval_mode: self.approval_mode,
                running: self.running,
                resumable: self.turn_resumable,
                image_count: self.draft_images.len(),
                width: cols.saturating_sub(4).max(1),
                color: self.color,
            });
            hints.borrow_mut().set_text(&text);
        }
    }
}

// ---------------------------------------------------------------------------
// AppInner: restante da implementação (acrescentado ao impl acima).
// ---------------------------------------------------------------------------

impl AppInner {
    fn pop_action(&self) -> Option<AppAction> {
        self.actions.borrow_mut().pop_front()
    }

    fn drain_queues(&mut self, now: Instant) {
        if self
            .subagents
            .borrow_mut()
            .refresh(now, &self.client, &self.session.id)
        {
            self.render_flags.request(false);
        }
        if let Some(result) = self.session_name_rx.as_ref().map(mpsc::Receiver::try_recv) {
            match result {
                Ok(summary) => {
                    self.session_name_rx = None;
                    if self.session.id == summary.id {
                        self.session.title = summary.title;
                        self.sync_pi_status();
                    }
                }
                Err(mpsc::TryRecvError::Disconnected) => self.session_name_rx = None,
                Err(mpsc::TryRecvError::Empty) => {}
            }
        }
        // SSE
        let mut sse_events: Vec<SseOut> = Vec::new();
        if let Some(rx) = &self.sse_rx {
            while let Ok(item) = rx.try_recv() {
                sse_events.push(item);
            }
        }
        for item in sse_events {
            match item {
                SseOut::Event(event) => self.handle_realtime_event(&event),
                SseOut::Status(status) => {
                    if status == SseConnectionStatus::Reconnecting {
                        self.sse_reconnect_pending = true;
                    }
                    self.sse_status = status;
                    self.sync_status_header();
                    self.render_flags.request(false);
                }
                SseOut::Connected => {
                    let was_reconnecting = self.sse_reconnect_pending;
                    self.sse_reconnect_pending = false;
                    self.sse_status = SseConnectionStatus::Connected;
                    self.sync_status_header();
                    // Reconexão após queda pode ter perdido eventos do turno
                    // em andamento; ressincroniza a partir do histórico.
                    if was_reconnecting && self.running {
                        self.resync_session_from_host();
                    }
                }
                SseOut::Error(_) => {}
            }
        }
        // Ações (submit do editor, callbacks do slash-context, aprovação por mouse)
        while let Some(action) = self.pop_action() {
            match action {
                AppAction::Submit(raw) => {
                    if self.clipboard_read_in_flight {
                        if let Some(editor) = &self.editor {
                            editor.borrow_mut().set_text(&raw, false);
                        }
                    } else {
                        self.submit_line_dispatch(&raw);
                    }
                }
                AppAction::Approval(decision) => self.submit_approval_decision(decision),
                AppAction::Print(text) => self.write_log_line(&text),
                AppAction::PrintError(text) => self.print_error_line(&text),
                AppAction::SetModel(m) => {
                    self.model = m;
                    self.persist_preferences();
                    self.sync_pi_status();
                }
                AppAction::SetApprovalMode(m) => {
                    self.approval_mode = m;
                    self.sync_pi_status();
                }
                AppAction::SetPlanMode(plan) => {
                    self.plan_mode = plan;
                    self.persist_preferences();
                    self.sync_pi_status();
                }
                AppAction::SetGoal(goal) => {
                    self.goal = goal.filter(|g| !g.trim().is_empty());
                    self.persist_preferences();
                }
                AppAction::SetSession(detail) => self.set_session(*detail),
                AppAction::OpenSessionPicker(sessions) => self.open_session_picker(sessions),
                AppAction::OpenModelPicker => self.open_model_picker_modal(),
                AppAction::QuitApp => {
                    self.closed = true;
                    self.quit_flag.store(true, Ordering::Relaxed);
                }
                AppAction::SessionSent => {
                    self.running = true;
                    self.sync_pi_status();
                }
                AppAction::AdoptSkills(skills, workspace) => {
                    let current = if self.session.workspace.is_empty() {
                        self.cwd.clone()
                    } else {
                        self.session.workspace.clone()
                    };
                    if workspace == current {
                        self.skills = skills;
                        self.sync_autocomplete();
                    }
                }
                AppAction::SessionSelect { value, generation } => {
                    self.session_picker_select(value, generation)
                }
                AppAction::SessionPickerCancel { generation } => {
                    if self
                        .session_picker
                        .as_ref()
                        .is_some_and(|p| p.generation == generation)
                    {
                        self.session_picker = None;
                        self.sync_pi_status();
                    }
                }
            }
        }
        // Aviso de update pendente (impresso via stdout, como console.log do TS).
        if !self.notice_done {
            if let Some(at) = self.notice_at {
                if now >= at {
                    self.notice_done = true;
                    self.check_update_notice();
                }
            }
        }
        // Shine animado do brand.
        if self.color && !self.reduced_motion {
            let due = self.shine_next_at.is_some_and(|t| now >= t);
            if due {
                self.shine_frame = (self.shine_frame + 1) % 40;
                self.shine_next_at = Some(now + Duration::from_millis(100));
                if self.shine_frame <= "Ivvo".len() {
                    self.shine_column = Some(self.shine_frame);
                    self.sync_status_header();
                    self.render_flags.request(false);
                } else {
                    self.shine_column = None;
                }
            }
        }
        if self.closed {
            self.quit_flag.store(true, Ordering::Relaxed);
        }
    }

    fn submit_line_dispatch(&mut self, raw: &str) {
        let value = raw.trim();
        if value.is_empty() && self.draft_images.is_empty() {
            return;
        }
        if value.starts_with('/') {
            self.submit_slash(value);
        } else {
            self.submit_user_line(value);
        }
    }

    // -- input listener (caminho pi) ---------------------------------------------

    fn handle_pi_key(
        &mut self,
        data: &str,
        flags: &RenderFlags,
        quit: &AtomicBool,
    ) -> InputListenerResult {
        if is_key_release(data) {
            return InputListenerResult::Pass;
        }
        let parsed = crate::legacy::parse_terminal_key(data);
        let is_ctrl_c = matches_key(data, "ctrl+c");

        let mut subagents = self.subagents.borrow_mut();
        if subagents.is_open() {
            subagents.handle_key(data, &self.kb, &self.client, &self.session.id);
            flags.request(false);
            return InputListenerResult::Consume;
        }
        if self.pending_approval.is_none()
            && self.session_picker.is_none()
            && !self.model_picker_open
            && self.kb.matches(data, "tui.subagents.open")
        {
            subagents.open();
            subagents.refresh(Instant::now(), &self.client, &self.session.id);
            flags.request(false);
            return InputListenerResult::Consume;
        }
        drop(subagents);

        if self.pending_approval.is_some() && !is_ctrl_c {
            match data.chars().next() {
                Some('y') | Some('Y') => self.submit_approval_decision(ApprovalDecision::Approve),
                Some('a') | Some('A') => {
                    self.submit_approval_decision(ApprovalDecision::AllowSession)
                }
                Some('n') | Some('N') => self.submit_approval_decision(ApprovalDecision::Deny),
                _ => {}
            }
            return InputListenerResult::Consume;
        }
        if self.session_picker.is_some() && self.pending_approval.is_none() {
            return InputListenerResult::Pass;
        }
        if self.model_picker_open || matches!(parsed, ParsedKey::Ctrl('m') | ParsedKey::AltM) {
            if matches!(parsed, ParsedKey::Ctrl('m') | ParsedKey::AltM) && !self.model_picker_open {
                self.open_model_picker_modal();
            } else {
                self.model_picker_key(&parsed);
            }
            return InputListenerResult::Consume;
        }
        if matches_key(data, "ctrl+o") {
            self.toggle_tool_groups();
            return InputListenerResult::Consume;
        }
        if matches_key(data, "ctrl+v") {
            if !self.clipboard_read_in_flight {
                self.paste_into_composer();
            }
            return InputListenerResult::Consume;
        }
        let scroll_not_end = self
            .scroll
            .as_ref()
            .is_some_and(|rc| !rc.borrow().is_at_end());
        let editor_showing = self
            .editor
            .as_ref()
            .is_some_and(|rc| rc.borrow().is_showing_autocomplete());
        // Esc é contextual e cancelar a geração é o último recurso: só roda
        // quando nenhum outro estado está esperando o Esc. A ordem abaixo é
        // a prioridade:
        //   1) autocomplete aberto → o editor fecha o menu (Pass adiante);
        //   2) rascunho com imagens → remove a última;
        //   3) transcript fora do fim → volta ao latest (o hint promete);
        //   4) geração em andamento → cancela.
        if matches_key(data, "escape") && !editor_showing {
            if !self.draft_images.is_empty() {
                self.draft_images.pop();
                self.sync_pi_status();
                return InputListenerResult::Consume;
            }
            if scroll_not_end {
                if let Some(scroll) = &self.scroll {
                    scroll.borrow_mut().scroll_to_end();
                }
                self.render_flags.request(false);
                return InputListenerResult::Consume;
            }
            if self.running {
                self.cancel_running_generation();
                return InputListenerResult::Consume;
            }
        }
        if !self.running && self.turn_resumable && matches_key(data, "ctrl+r") {
            self.resend_turn();
            return InputListenerResult::Consume;
        }
        if scroll_not_end && matches_key(data, "alt+b") {
            if let Some(scroll) = &self.scroll {
                scroll.borrow_mut().scroll_to_end();
            }
            self.render_flags.request(false);
            return InputListenerResult::Consume;
        }
        if matches_key(data, "shift+tab") {
            self.cycle_approval_mode_action();
            return InputListenerResult::Consume;
        }
        if matches_key(data, "ctrl+l") {
            flags.request(true);
            return InputListenerResult::Consume;
        }
        if is_ctrl_c {
            if self.running {
                self.cancel_running_generation();
            } else {
                self.closed = true;
                quit.store(true, Ordering::Relaxed);
            }
            return InputListenerResult::Consume;
        }
        InputListenerResult::Pass
    }

    fn cancel_running_generation(&mut self) {
        let client = self.client.clone();
        let sid = self.session.id.clone();
        std::thread::spawn(move || {
            let _ = client.cancel_session(&sid);
        });
        self.running = false;
        self.turn_resumable = true;
        self.activity = TurnActivity::default();
        self.finish_turn_stream();
        self.pending_turn = None;
        if let Some(loader) = &self.loader {
            loader.borrow_mut().stop();
        }
        self.loader = None;
        self.write_log_line("Generation cancelled.");
        self.sync_pi_status();
    }

    /// Reenvia o turno interrompido (Ctrl+R) sem anexar mensagem nova: o host
    /// retoma o agent loop a partir do histórico persistido.
    fn resend_turn(&mut self) {
        if self.running || !self.turn_resumable || self.pending_approval.is_some() {
            return;
        }
        let Some(last_user) = self
            .session
            .messages
            .iter()
            .rev()
            .find(|m| m.role == "user")
            .map(|m| m.text.clone())
        else {
            self.turn_resumable = false;
            return;
        };
        let session_id = self.session.id.clone();
        self.pending_turn = Some(PendingTurn {
            session_id: session_id.clone(),
            text: last_user,
            saw_answer: false,
            reconciling: false,
        });
        self.running = true;
        self.turn_resumable = false;
        self.activity = TurnActivity::default();
        self.finish_turn_stream();
        self.turn_diffs.clear();
        self.sync_pi_status();
        match self
            .client
            .continue_session(&session_id, Some(&self.model), self.plan_mode)
        {
            Ok(_) => {}
            Err(e) => {
                self.running = false;
                self.pending_turn = None;
                self.turn_resumable = true;
                self.print_error_line(&format!("Resend failed: {}", e.message));
            }
        }
        self.sync_pi_status();
    }

    fn toggle_tool_groups(&mut self) {
        let any_collapsed = self.tool_groups.iter().any(|g| !g.borrow().expanded);
        let target = any_collapsed;
        for group in &self.tool_groups {
            group.borrow_mut().set_expanded(target);
        }
        self.render_flags.request(false);
    }

    fn cycle_approval_mode_action(&mut self) {
        let next = crate::backend_client::next_approval_mode(self.approval_mode);
        match self.client.set_approval_mode(next) {
            Ok(updated) => {
                self.approval_mode = updated;
                let style = MakeStyle::new(self.color);
                self.write_log_line(&format!(
                    "Approval mode -> {}",
                    crate::format::format_approval_mode_badge(updated, &style)
                ));
                self.sync_pi_status();
            }
            Err(e) => {
                self.write_log_line(&format!("Failed to cycle approval mode: {}", e.message));
            }
        }
    }

    // -- modelo / sessão pickers ----------------------------------------------------

    fn open_model_picker_modal(&mut self) {
        if self.models.is_empty() {
            self.write_log_line("No models available.");
            return;
        }
        self.model_picker_index = self
            .models
            .iter()
            .position(|m| m.id == self.model)
            .unwrap_or(0);
        self.model_picker_open = true;
        self.sync_pi_status();
    }

    fn model_picker_key(&mut self, parsed: &ParsedKey) {
        if self.models.is_empty() {
            self.model_picker_open = false;
            self.sync_pi_status();
            return;
        }
        let len = self.models.len();
        match parsed {
            ParsedKey::Ctrl('c') => {
                self.model_picker_open = false;
                self.sync_pi_status();
                return;
            }
            ParsedKey::Escape => {
                self.model_picker_open = false;
                self.sync_pi_status();
                return;
            }
            ParsedKey::Ctrl('m') | ParsedKey::AltM => {
                self.model_picker_open = false;
                self.sync_pi_status();
                return;
            }
            ParsedKey::Up => {
                self.model_picker_index = (self.model_picker_index + len - 1) % len;
            }
            ParsedKey::Down => {
                self.model_picker_index = (self.model_picker_index + 1) % len;
            }
            ParsedKey::Text(t) if t == "k" => {
                self.model_picker_index = (self.model_picker_index + len - 1) % len;
            }
            ParsedKey::Text(t) if t == "j" => {
                self.model_picker_index = (self.model_picker_index + 1) % len;
            }
            ParsedKey::Enter => {
                self.select_model_at(self.model_picker_index);
                return;
            }
            ParsedKey::Text(t) => {
                let mut chars = t.chars();
                if let (Some(d), None) = (chars.next(), chars.next()) {
                    if ('1'..='9').contains(&d) {
                        let idx = (d as u32 - '1' as u32) as usize;
                        if idx < len {
                            self.select_model_at(idx);
                            return;
                        }
                    }
                }
                return;
            }
            _ => return,
        }
        self.sync_pi_status();
    }

    fn select_model_at(&mut self, idx: usize) {
        if let Some(model) = self.models.get(idx) {
            self.model = model.id.clone();
            let label = format_model_label(&model.id);
            let id = model.id.clone();
            self.model_picker_open = false;
            self.persist_preferences();
            self.write_log_line(&format!("Model switched to {} ({})", label, id));
            self.sync_pi_status();
        }
    }

    fn open_session_picker(&mut self, sessions: Vec<SessionSummary>) {
        self.picker_generation += 1;
        let generation = self.picker_generation;
        let color = self.color;
        let header_text = format!(
            "{}{}",
            palette::bold(&palette::fg("accent", "Sessions", color), color),
            palette::fg("muted", "  ↑↓ navigate · Enter open · Esc back", color)
        );
        let header_rc = Rc::new(RefCell::new(Text::new(&header_text, 1, 0)));
        let items: Vec<SelectItem> = sessions
            .iter()
            .map(|s| {
                let sanitized: String = crate::format::strip_ansi(&s.title)
                    .split_whitespace()
                    .collect::<Vec<_>>()
                    .join(" ")
                    .chars()
                    .filter(|c| {
                        let cp = *c as u32;
                        !(cp < 0x20 || (0x7f..=0x9f).contains(&cp))
                    })
                    .collect();
                let title = if sanitized.trim().is_empty() {
                    "Untitled".to_string()
                } else {
                    sanitized.trim().to_string()
                };
                SelectItem {
                    value: s.id.clone(),
                    label: format!("{}  ·  {}", title, s.id),
                    ..Default::default()
                }
            })
            .collect();
        let rows = terminal_size().1;
        let max_visible = (rows as i32 - 6).clamp(1, 9) as usize;
        let theme = SelectListTheme {
            selected_prefix: Rc::new(move |t: &str| palette::fg("accent", t, color)),
            selected_text: Rc::new(move |t: &str| {
                palette::bold(&palette::fg("accent", t, color), color)
            }),
            description: Rc::new(move |t: &str| palette::fg("muted", t, color)),
            scroll_info: Rc::new(move |t: &str| palette::dim(t, color)),
            no_match: Rc::new(move |t: &str| {
                palette::fg(
                    "muted",
                    if t.is_empty() {
                        "  No sessions here · /new to create one"
                    } else {
                        t
                    },
                    color,
                )
            }),
        };
        let list = SelectList::new(
            items,
            max_visible,
            theme,
            SelectListLayoutOptions {
                truncate_primary: Some(Rc::new(
                    |ctx: &crate::pi_tui::components::select_list::TruncatePrimaryContext| {
                        let text = &ctx.text;
                        if let Some(idx) = text.rfind("  ·  ") {
                            let (title_part, suffix) = text.split_at(idx);
                            let suffix_w = crate::pi_tui::utils::visible_width(suffix);
                            if ctx.max_width <= suffix_w {
                                crate::pi_tui::utils::truncate_to_width(
                                    suffix,
                                    ctx.max_width,
                                    "",
                                    false,
                                )
                            } else {
                                format!(
                                    "{}{}",
                                    crate::pi_tui::utils::truncate_to_width(
                                        title_part,
                                        ctx.max_width - suffix_w,
                                        "...",
                                        false
                                    ),
                                    suffix
                                )
                            }
                        } else {
                            text.clone()
                        }
                    },
                )),
                ..Default::default()
            },
        );
        let list_rc = Rc::new(RefCell::new(list));
        {
            let q_sel = self.actions.clone();
            let q_cancel = self.actions.clone();
            let gen = generation;
            let mut l = list_rc.borrow_mut();
            l.on_select = Some(Rc::new(move |item: &SelectItem| {
                q_sel.borrow_mut().push_back(AppAction::SessionSelect {
                    value: item.value.clone(),
                    generation: gen,
                });
            }));
            l.on_cancel = Some(Rc::new(move || {
                q_cancel
                    .borrow_mut()
                    .push_back(AppAction::SessionPickerCancel { generation: gen });
            }));
        }
        let mut view = Container::new();
        view.add_child(Box::new(Shared(header_rc)));
        view.add_child(Box::new(Shared(list_rc.clone())));
        let view_rc = Rc::new(RefCell::new(view));
        self.session_picker = Some(SessionPickerState {
            view: view_rc,
            list: list_rc,
            generation,
        });
        self.sync_pi_status();
    }

    fn session_picker_select(&mut self, value: String, generation: u64) {
        if self.session_opening {
            return;
        }
        if self
            .session_picker
            .as_ref()
            .is_none_or(|p| p.generation != generation)
        {
            return;
        }
        if value == self.session.id {
            self.session_picker = None;
            self.sync_pi_status();
            return;
        }
        self.session_opening = true;
        let result = self.client.get_session(&value);
        self.session_opening = false;
        match result {
            Ok(detail) => {
                if self
                    .session_picker
                    .as_ref()
                    .is_some_and(|p| p.generation == generation)
                {
                    self.session_picker = None;
                    self.set_session(detail);
                }
            }
            Err(e) => {
                self.session_picker = None;
                let msg = format!("Could not open session: {}", e.message);
                let colored = palette::fg("error", &msg, self.color);
                self.write_log_line(&colored);
                self.sync_pi_status();
            }
        }
    }

    // -- sessão / conversa --------------------------------------------------------------

    fn set_session(&mut self, next: SessionDetail) {
        if self.session.id != next.id {
            self.subagents.borrow_mut().close();
        }
        let old_workspace = if self.session.workspace.is_empty() {
            self.cwd.clone()
        } else {
            self.session.workspace.clone()
        };
        let new_workspace = if next.workspace.is_empty() {
            self.cwd.clone()
        } else {
            next.workspace.clone()
        };
        if new_workspace != old_workspace {
            self.skills.clear();
            self.sync_autocomplete();
            self.refresh_skills();
        }
        self.turn_diffs.clear();
        self.pending_approval = next.pending_approval.clone();
        self.reset_conversation_view(next);
    }

    fn reset_conversation_view(&mut self, next: SessionDetail) {
        if let Some(editor) = &self.editor {
            editor.borrow_mut().clear_history();
            editor.borrow_mut().set_text("", false);
        }
        for msg in &next.messages {
            if msg.role == "user" {
                self.remember_prompt(&msg.text);
            }
        }
        if let Some(home) = &self.home {
            home.borrow_mut().stop();
        }
        self.home = None;
        if let Some(transcript) = &self.transcript {
            transcript.borrow_mut().clear();
        }
        self.assistant_text = None;
        self.pending_turn = None;
        self.activity = TurnActivity::default();
        self.streaming_assistant_text.clear();
        self.draft_images.clear();
        self.running = next.state == "running" || next.state == "waiting_approval";
        self.turn_resumable = matches!(next.state.as_str(), "failed" | "cancelled");
        self.tool_groups.clear();
        self.last_tool_group = None;
        self.last_was_tool_group = false;
        self.session = next.clone();

        if let Some(history) = &self.history_container {
            history.borrow_mut().clear();
            if next.messages.is_empty() {
                let home_view = self.make_home_view();
                self.home = Some(home_view.clone());
                history.borrow_mut().add_child(Box::new(Shared(home_view)));
            }
            if let Some(transcript) = &self.transcript {
                history
                    .borrow_mut()
                    .add_child(Box::new(Shared(transcript.clone())));
            }
        }

        if !next.messages.is_empty() {
            let tails: Vec<SessionDetail> = vec![next.clone()];
            let _ = tails;
            for msg in next
                .messages
                .iter()
                .rev()
                .take(60)
                .collect::<Vec<_>>()
                .into_iter()
                .rev()
            {
                let blocks = msg.blocks.clone().unwrap_or_default();
                let effective_blocks = if blocks.is_empty() {
                    vec![crate::backend_client::MessageBlock {
                        block_type: "text".into(),
                        text: Some(msg.text.clone()),
                        ..Default::default()
                    }]
                } else {
                    blocks
                };
                for block in effective_blocks {
                    match block.block_type.as_str() {
                        "tool_call" => {
                            let name = block.name.clone().unwrap_or_else(|| "tool".to_string());
                            let card = format_tool_call_card(
                                &name,
                                block.arguments.as_ref().unwrap_or(&Value::Null),
                                block.summary.as_ref(),
                                self.color,
                            );
                            self.append_tool_card(&card, "call");
                        }
                        "tool_result" => {
                            let card = format_tool_result_card(
                                None,
                                block.is_error(),
                                block.content.as_deref().unwrap_or(""),
                                None,
                                self.color,
                            );
                            self.append_tool_card(&card, "result");
                        }
                        "text" => {
                            let text = block.text.clone().unwrap_or_default();
                            if text.trim().is_empty() {
                                continue;
                            }
                            if msg.role == "user" {
                                self.append_user_message(&text);
                            } else if msg.role == "assistant" {
                                self.append_markdown(&text);
                            }
                        }
                        _ => {}
                    }
                }
            }
        }
        if let Some(scroll) = &self.scroll {
            scroll.borrow_mut().scroll_to(0, false);
        }
        self.sync_pi_status();
        self.render_flags.request(true);
    }

    fn make_home_view(&self) -> Rc<RefCell<HomeView>> {
        let cache = self.home_state_cache.clone();
        let get_state: Rc<dyn Fn() -> HomeScreenState> = Rc::new(move || cache.borrow().clone());

        Rc::new(RefCell::new(HomeView::new(
            get_state,
            Rc::new(|| terminal_size().1),
            self.color,
            self.reduced_motion,
        )))
    }

    fn remember_prompt(&mut self, text: &str) {
        if let Some(editor) = &self.editor {
            editor.borrow_mut().add_to_history(text);
        }
    }

    fn dismiss_home(&mut self) {
        if let Some(home) = self.home.take() {
            home.borrow_mut().stop();
            let id = Shared::id_of(&home);
            if let Some(history) = &self.history_container {
                history.borrow_mut().remove_child(id);
            }
        }
        self.render_flags.request(false);
    }

    fn append_user_message(&mut self, text: &str) {
        let bubble = self.user_message_component(text);
        if let Some(transcript) = &self.transcript {
            transcript.borrow_mut().add_child(Box::new(Shared(bubble)));
        }
        self.last_was_tool_group = false;
    }

    fn user_message_component(&self, text: &str) -> Rc<RefCell<Text>> {
        let color = self.color;
        let label = palette::bold(&palette::fg("accent", "You", color), color);
        let body = palette::fg("ink", &format!("❯ {}", text), color);
        let content = format!("{}\n{}", label, body);
        if color {
            Rc::new(RefCell::new(Text::with_bg(
                &content,
                2,
                1,
                Rc::new(|line: &str| format!("\x1b[48;2;9;62;57m{}\x1b[49m", line)),
            )))
        } else {
            Rc::new(RefCell::new(Text::new(&content, 2, 1)))
        }
    }

    fn append_markdown(&mut self, text: &str) {
        let node = Rc::new(RefCell::new(MarkdownText::new(text, self.color)));
        if let Some(transcript) = &self.transcript {
            transcript.borrow_mut().add_child(Box::new(Shared(node)));
        }
        self.last_was_tool_group = false;
    }

    fn append_tool_card(&mut self, card: &str, kind: &str) {
        if self.last_was_tool_group {
            if let Some(group) = &self.last_tool_group {
                group.borrow_mut().append(card, kind);
                self.render_flags.request(false);
                return;
            }
        }
        let flags = self.render_flags.clone();
        let group = ToolCallGroup::new(self.color, Rc::new(move || flags.request(false)));
        group.borrow_mut().append(card, kind);
        if let Some(transcript) = &self.transcript {
            transcript
                .borrow_mut()
                .add_child(Box::new(Shared(group.clone())));
        }
        self.tool_groups.push(group.clone());
        self.last_tool_group = Some(group);
        self.last_was_tool_group = true;
        self.render_flags.request(false);
    }

    fn write_log_line(&mut self, text: &str) {
        let trimmed = text.trim_end_matches('\n');
        if let Some(transcript) = &self.transcript {
            transcript
                .borrow_mut()
                .add_child(Box::new(Shared(Rc::new(RefCell::new(Text::new(
                    trimmed, 0, 0,
                ))))));
        }
        self.last_was_tool_group = false;
        self.last_tool_group = None;
        self.sync_pi_status();
        self.render_flags.request(false);
    }

    fn print_error_line(&mut self, text: &str) {
        if self.color {
            let msg = format!("\x1b[31m{}\x1b[39m", text);
            self.write_log_line(&msg);
        } else {
            self.write_log_line(text);
        }
    }

    // -- submit ------------------------------------------------------------------------

    fn submit_slash(&mut self, text: &str) {
        if self.color {
            self.write_log_line(&format!("\x1b[2m❯ {}\x1b[22m", text));
        } else {
            self.write_log_line(&format!("❯ {}", text));
        }
        let ctx = self.make_slash_ctx();
        match execute_slash_command(&ctx, text) {
            Ok(_) => {}
            Err(e) => {
                let msg = format!("Command error: {}", e);
                self.print_error_line(&msg);
            }
        }
    }

    fn make_slash_ctx(&self) -> SlashCommandContext {
        let q = self.actions.clone();
        let client_for_refresh = self.client.clone();
        let workspace_skills = if self.session.workspace.is_empty() {
            self.cwd.clone()
        } else {
            self.session.workspace.clone()
        };
        let q_refresh = q.clone();
        let workspace_for_refresh = workspace_skills.clone();
        SlashCommandContext {
            client: self.client.clone(),
            cwd: self.cwd.clone(),
            session_id: self.session.id.clone(),
            model: self.model.clone(),
            approval_mode: self.approval_mode,
            plan_mode: self.plan_mode,
            goal: self.goal.clone(),
            color: self.color,
            available_models: self.models.clone(),
            available_skills: self.skills.clone(),
            refresh_skills: Some(Rc::new(move || {
                let skills = client_for_refresh
                    .list_skills(Some(&workspace_for_refresh))
                    .unwrap_or_default();
                q_refresh.borrow_mut().push_back(AppAction::AdoptSkills(
                    skills.clone(),
                    workspace_for_refresh.clone(),
                ));
                skills
            })),
            set_session: Rc::new({
                let q = q.clone();
                move |next: SessionDetail| {
                    q.borrow_mut()
                        .push_back(AppAction::SetSession(Box::new(next)))
                }
            }),
            set_model: Rc::new({
                let q = q.clone();
                move |m: String| q.borrow_mut().push_back(AppAction::SetModel(m))
            }),
            set_approval_mode: Rc::new({
                let q = q.clone();
                move |mode: ApprovalMode| q.borrow_mut().push_back(AppAction::SetApprovalMode(mode))
            }),
            set_plan_mode: Rc::new({
                let q = q.clone();
                move |plan: bool| q.borrow_mut().push_back(AppAction::SetPlanMode(plan))
            }),
            set_goal: Rc::new({
                let q = q.clone();
                move |goal: Option<String>| q.borrow_mut().push_back(AppAction::SetGoal(goal))
            }),
            print: Rc::new({
                let q = q.clone();
                move |text: &str| q.borrow_mut().push_back(AppAction::Print(text.to_string()))
            }),
            print_error: Rc::new({
                let q = q.clone();
                move |text: &str| {
                    q.borrow_mut()
                        .push_back(AppAction::PrintError(text.to_string()))
                }
            }),
            open_session_picker: Some(Rc::new({
                let q = q.clone();
                move |sessions: Vec<SessionSummary>| {
                    q.borrow_mut()
                        .push_back(AppAction::OpenSessionPicker(sessions))
                }
            })),
            open_model_picker: Some(Rc::new({
                let q = q.clone();
                move || q.borrow_mut().push_back(AppAction::OpenModelPicker)
            })),
            quit: Some(Rc::new({
                let q = q.clone();
                move || q.borrow_mut().push_back(AppAction::QuitApp)
            })),
            on_session_message_sent: Some(Rc::new({
                let q = q.clone();
                move || q.borrow_mut().push_back(AppAction::SessionSent)
            })),
        }
    }

    fn submit_user_line(&mut self, value: &str) {
        self.turn_resumable = false;
        let session_id = self.session.id.clone();
        self.pending_turn = Some(PendingTurn {
            session_id: session_id.clone(),
            text: value.to_string(),
            saw_answer: false,
            reconciling: false,
        });
        let had_prior_user = self.session.messages.iter().any(|m| m.role == "user");
        let images = std::mem::take(&mut self.draft_images);
        let label = if images.is_empty() {
            String::new()
        } else {
            format!("[{} PNG]", images.len())
        };
        let display = [value, label.as_str()]
            .iter()
            .filter(|s| !s.is_empty())
            .cloned()
            .collect::<Vec<_>>()
            .join(" ");
        self.append_user_message(&display);
        self.running = true;
        self.turn_diffs.clear();
        self.activity = TurnActivity::default();
        self.streaming_assistant_text.clear();
        self.assistant_text = None;
        self.dismiss_home();
        if let Some(scroll) = &self.scroll {
            scroll.borrow_mut().scroll_to_end();
        }
        self.sync_pi_status();

        let attachments: Vec<crate::backend_client::Attachment> = images
            .iter()
            .enumerate()
            .map(|(i, img)| crate::backend_client::Attachment {
                name: format!("clipboard-{}.png", i + 1),
                encoding: "base64".to_string(),
                content: base64_of(img),
            })
            .collect();
        let result = self.client.send_message(
            &session_id,
            value,
            Some(&self.model),
            Some(self.plan_mode),
            &attachments,
        );
        match result {
            Ok(_) => {
                if self.session.id == session_id {
                    self.remember_prompt(value);
                    if !had_prior_user {
                        let summary = self.session.summary.clone();
                        let client = self.client.clone();
                        let (tx, rx) = mpsc::channel();
                        self.session_name_rx = Some(rx);
                        std::thread::spawn(move || {
                            if let Ok(named) = client.name_session_from_prompt(&summary, None) {
                                let _ = tx.send(named);
                            }
                        });
                    }
                }
            }
            Err(e) => {
                if self.session.id == session_id {
                    let same_turn = self
                        .pending_turn
                        .as_ref()
                        .is_some_and(|t| t.session_id == session_id && t.text == value);
                    if same_turn {
                        self.pending_turn = None;
                    }
                    self.running = false;
                    let mut restored = images;
                    restored.append(&mut self.draft_images);
                    self.draft_images = restored;
                    if let Some(editor) = &self.editor {
                        if editor.borrow().get_text().is_empty() {
                            editor.borrow_mut().set_text(value, false);
                        }
                    }
                    self.print_error_line(&format!("Send failed: {}", e.message));
                }
            }
        }
        self.sync_pi_status();
    }

    // -- aprovação ---------------------------------------------------------------------

    fn submit_approval_decision(&mut self, decision: ApprovalDecision) {
        let Some(approval) = self.pending_approval.clone() else {
            return;
        };
        if self.submitting_approval_id.as_deref() == Some(approval.id.as_str()) {
            return;
        }
        let session_id = approval
            .session_id
            .clone()
            .unwrap_or_else(|| self.session.id.clone());
        self.submitting_approval_id = Some(approval.id.clone());
        let result = self
            .client
            .resolve_approval(&approval.id, decision, Some(&session_id));
        self.submitting_approval_id = None;
        match result {
            Ok(_) => {
                if self
                    .pending_approval
                    .as_ref()
                    .is_some_and(|p| p.id == approval.id)
                {
                    self.pending_approval = None;
                    self.sync_pi_status();
                }
            }
            Err(e) => {
                if self
                    .pending_approval
                    .as_ref()
                    .is_some_and(|p| p.id == approval.id)
                {
                    self.print_error_line(&format!("Approval error: {}", e.message));
                }
            }
        }
    }

    // -- clipboard -----------------------------------------------------------------------

    fn paste_into_composer(&mut self) {
        if self.clipboard_read_in_flight {
            return;
        }
        self.clipboard_read_in_flight = true;
        let session_id_at_start = self.session.id.clone();
        let bail = |inner: &AppInner| {
            inner.closed || inner.session.id != session_id_at_start || inner.model_picker_open
        };
        let reader = self.read_clipboard.clone();
        match reader(ClipboardFormat::Png) {
            Ok(Some(ClipboardContent::Image(bytes))) => {
                if bail(self) {
                    self.clipboard_read_in_flight = false;
                    return;
                }
                if !bytes.starts_with(&PNG_MAGIC) {
                    let msg = palette::fg("accent", "Clipboard image must be PNG.", self.color);
                    self.write_log_line(&msg);
                    self.clipboard_read_in_flight = false;
                    return;
                }
                let total: usize =
                    self.draft_images.iter().map(|i| i.len()).sum::<usize>() + bytes.len();
                if total > MAX_CLIPBOARD_IMAGE_BYTES {
                    let msg =
                        palette::fg("accent", "Draft images exceed 1 MiB in total.", self.color);
                    self.write_log_line(&msg);
                    self.clipboard_read_in_flight = false;
                    return;
                }
                self.draft_images.push(bytes);
                self.clipboard_read_in_flight = false;
                self.sync_pi_status();
                return;
            }
            Ok(_) => {}
            Err(e) => {
                let msg = palette::fg("accent", &e, self.color);
                self.write_log_line(&msg);
                self.clipboard_read_in_flight = false;
                return;
            }
        }
        if bail(self) {
            self.clipboard_read_in_flight = false;
            return;
        }
        match reader(ClipboardFormat::Text) {
            Ok(Some(ClipboardContent::Text(text))) => {
                if bail(self) {
                    self.clipboard_read_in_flight = false;
                    return;
                }
                let cleaned: String = text.chars().filter(|&c| c != '\x1b').collect();
                let flags = self.render_flags.clone();
                let _ = flags;
                let ctx = InputContext {
                    kb: self.kb.clone(),
                    request_render: Rc::new({
                        let f = self.render_flags.clone();
                        move |force: bool| f.request(force)
                    }),
                };
                let data = format!("\x1b[200~{}\x1b[201~", cleaned);
                if let Some(editor) = &self.editor {
                    editor.borrow_mut().handle_input(&data, &ctx);
                }
                self.render_flags.request(false);
            }
            Ok(_) => {}
            Err(e) => {
                let msg = palette::fg("accent", &e, self.color);
                self.write_log_line(&msg);
            }
        }
        self.clipboard_read_in_flight = false;
    }

    // -- autocomplete / skills --------------------------------------------------------------

    fn sync_autocomplete(&mut self) {
        let Some(editor) = &self.editor else { return };
        let workspace = if self.session.workspace.is_empty() {
            self.cwd.clone()
        } else {
            self.session.workspace.clone()
        };
        let mut commands: Vec<AcSlashCommand> = crate::commands::SLASH_COMMANDS
            .iter()
            .map(|spec| AcSlashCommand {
                name: spec.name.to_string(),
                description: Some(spec.description.to_string()),
                argument_hint: spec.arg_hints.map(|s| s.to_string()),
                get_argument_completions: None,
            })
            .collect();
        for skill in &self.skills {
            commands.push(AcSlashCommand {
                name: format!("skill:{}", skill.name),
                description: Some(skill.description.clone()),
                argument_hint: None,
                get_argument_completions: None,
            });
        }
        let fd_path = which("fd").or_else(|| which("fdfind"));
        let provider = CombinedAutocompleteProvider::new(
            commands,
            Path::new(&workspace).to_path_buf(),
            fd_path,
            vec![],
            false,
        );
        let boxed: Rc<RefCell<Box<dyn AutocompleteProvider>>> =
            Rc::new(RefCell::new(Box::new(provider)));
        editor.borrow_mut().set_autocomplete_provider(Some(boxed));
    }

    fn refresh_skills(&mut self) -> Vec<SkillCommandInfo> {
        let workspace = if self.session.workspace.is_empty() {
            self.cwd.clone()
        } else {
            self.session.workspace.clone()
        };
        match self.client.list_skills(Some(&workspace)) {
            Ok(skills) => {
                let current = if self.session.workspace.is_empty() {
                    self.cwd.clone()
                } else {
                    self.session.workspace.clone()
                };
                if workspace == current {
                    self.skills = skills.clone();
                    self.sync_autocomplete();
                }
                skills
            }
            Err(_) => self.skills.clone(),
        }
    }

    // -- SSE -------------------------------------------------------------------------------

    fn handle_realtime_event(&mut self, event: &crate::backend_client::RealtimeEvent) {
        let ty = event.event_type.as_str();
        if let Some(sid) = &event.session_id {
            if sid != &self.session.id
                && ty != "approval.mode_changed"
                && !ty.starts_with("session.")
            {
                return;
            }
        }
        let data = &event.data;
        let dstr = |keys: &[&str]| -> Option<String> {
            for k in keys {
                if let Some(Value::String(s)) = data.get(*k) {
                    if !s.is_empty() {
                        return Some(s.clone());
                    }
                }
            }
            None
        };
        self.activity.update(ty, data);
        match ty {
            "agent.started" | "assistant.reasoning" => self.sync_pi_status(),
            "assistant.delta" => {
                let text = dstr(&["text", "delta"]).unwrap_or_default();
                if self
                    .pending_turn
                    .as_ref()
                    .is_some_and(|_t| !text.trim().is_empty())
                {
                    if let Some(turn) = &mut self.pending_turn {
                        turn.saw_answer = true;
                    }
                }
                self.streaming_assistant_text.push_str(&text);
                if self.assistant_text.is_none() {
                    let node = Rc::new(RefCell::new(MarkdownText::new(
                        &self.streaming_assistant_text,
                        self.color,
                    )));
                    if let Some(transcript) = &self.transcript {
                        transcript
                            .borrow_mut()
                            .add_child(Box::new(Shared(node.clone())));
                    }
                    self.assistant_text = Some(node);
                } else if let Some(node) = &self.assistant_text {
                    node.borrow_mut().set_text(&self.streaming_assistant_text);
                }
                self.sync_pi_status();
            }
            "tool.called" => {
                if let Some(turn) = &mut self.pending_turn {
                    turn.saw_answer = false;
                }
                self.finish_turn_stream();
                let name = dstr(&["name", "tool"]).unwrap_or_else(|| "tool".to_string());
                let summary_value = build_event_summary(data);
                let card = format_tool_call_card(
                    &name,
                    data.get("arguments").unwrap_or(&Value::Null),
                    summary_value.as_ref(),
                    self.color,
                );
                self.append_tool_card(&card, "call");
                self.sync_pi_status();
            }
            "tool.result" => {
                if let Some(turn) = &mut self.pending_turn {
                    turn.saw_answer = false;
                }
                self.finish_turn_stream();
                let is_error = data
                    .get("isError")
                    .or_else(|| data.get("is_error"))
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false);
                let text = dstr(&["text", "content"]).unwrap_or_default();
                let card = format_tool_result_card(None, is_error, &text, None, self.color);
                self.append_tool_card(&card, "result");
                self.sync_pi_status();
            }
            "turn.diff" => {
                let path = dstr(&["path"]).unwrap_or_default();
                if !path.is_empty() {
                    self.turn_diffs.push(FileDiffEntry {
                        path,
                        operation: dstr(&["operation"]).unwrap_or_else(|| "edit".to_string()),
                        added: data.get("added").and_then(|v| v.as_f64()).unwrap_or(0.0),
                        removed: data.get("removed").and_then(|v| v.as_f64()).unwrap_or(0.0),
                        patch: dstr(&["patch"]).unwrap_or_default(),
                        call_id: dstr(&["callId", "call_id"]),
                        created_at: dstr(&["createdAt", "created_at"]),
                    });
                }
            }
            "approval.requested" => {
                self.finish_turn_stream();
                let id = dstr(&["id", "approvalId"]).unwrap_or_default();
                if !id.is_empty() {
                    self.pending_approval = Some(PendingApproval {
                        id,
                        tool: dstr(&["tool"]).unwrap_or_else(|| "tool".to_string()),
                        arguments: data
                            .get("arguments")
                            .cloned()
                            .unwrap_or_else(|| serde_json::json!({})),
                        created_at: dstr(&["createdAt"]).or_else(|| event.at.clone()),
                        session_id: dstr(&["sessionId"]).or_else(|| event.session_id.clone()),
                        call_id: dstr(&["callId"]),
                        human_title: dstr(&["humanTitle", "human_title"]),
                        human_description: dstr(&["humanDescription", "human_description"]),
                        target: dstr(&["target"]),
                        risk_level: dstr(&["riskLevel", "risk_level"]),
                        diff_stats: data
                            .get("diffStats")
                            .or_else(|| data.get("diff_stats"))
                            .and_then(crate::format::normalize_diff_stats),
                    });
                    self.running = true;
                    self.sync_pi_status();
                }
            }
            "approval.resolved" => {
                let outcome = data.get("outcome").cloned();
                let outcome_map = outcome.as_ref().and_then(|o| o.as_object()).cloned();
                let pick = |keys: &[&str]| -> Option<String> {
                    for k in keys {
                        if let Some(Value::String(s)) = data.get(*k) {
                            if !s.is_empty() {
                                return Some(s.clone());
                            }
                        }
                        if let Some(m) = &outcome_map {
                            if let Some(Value::String(s)) = m.get(*k) {
                                if !s.is_empty() {
                                    return Some(s.clone());
                                }
                            }
                        }
                    }
                    None
                };
                let id = pick(&["id", "approvalId", "approval_id"]).unwrap_or_default();
                let approved_flag = outcome_map
                    .as_ref()
                    .and_then(|m| m.get("approved"))
                    .and_then(|v| v.as_bool());
                let decision = pick(&["decision"]).unwrap_or_else(|| {
                    if approved_flag == Some(false) {
                        "deny".to_string()
                    } else {
                        "approve".to_string()
                    }
                });
                let approved = !matches!(decision.to_lowercase().as_str(), "deny" | "denied");
                let matches_pending = self
                    .pending_approval
                    .as_ref()
                    .is_some_and(|p| p.id == id || id.is_empty());
                if matches_pending {
                    let title = pick(&["humanTitle", "human_title"])
                        .or_else(|| {
                            self.pending_approval
                                .as_ref()
                                .and_then(|p| p.human_title.clone())
                        })
                        .or_else(|| self.pending_approval.as_ref().map(|p| p.tool.clone()))
                        .unwrap_or_default();
                    self.pending_approval = None;
                    let line = format!(
                        "{} {}",
                        if approved {
                            "✓ Approved:"
                        } else {
                            "✕ Denied:"
                        },
                        title
                    );
                    if self.color {
                        let colored =
                            palette::fg(if approved { "success" } else { "error" }, &line, true);
                        self.write_log_line(&colored);
                    } else {
                        self.write_log_line(&line);
                    }
                    self.sync_pi_status();
                }
            }
            "approval.mode_changed" => {
                if let Some(m) =
                    dstr(&["mode"]).and_then(|s| crate::backend_client::normalize_approval_mode(&s))
                {
                    if m != self.approval_mode {
                        self.approval_mode = m;
                        let style = MakeStyle::new(self.color);
                        self.write_log_line(&format!(
                            "Approval mode changed to {}",
                            crate::format::format_approval_mode_badge(m, &style)
                        ));
                        self.sync_pi_status();
                    }
                }
            }
            "session.created" | "session.cancelled" | "session.updated" => {
                if let Some(Value::Object(partial)) = data.get("session") {
                    let merged = merge_session_partial(&self.session, partial);
                    if merged.id == self.session.id {
                        self.session = merged;
                        if ty == "session.cancelled" {
                            self.pending_approval = None;
                            self.turn_resumable = true;
                        }
                        let st = self.session.state.as_str();
                        if self.running
                            && matches!(st, "idle" | "completed" | "failed" | "cancelled")
                        {
                            self.finish_turn_stream();
                            self.activity = TurnActivity::default();
                            self.running = false;
                            if let Some(loader) = &self.loader {
                                loader.borrow_mut().stop();
                            }
                            self.loader = None;
                        }
                        self.sync_pi_status();
                    }
                }
            }
            "command.result" => {
                if let Some(text) = dstr(&["text"]) {
                    self.write_log_line(&text);
                }
            }
            "assistant.done" | "agent.done" | "agent.finished" => {
                let reason = dstr(&["reason"]).unwrap_or_default();
                if let Some(turn) = self.pending_turn.clone() {
                    match reason.as_str() {
                        "Completed" | "EndTurn" => {
                            if turn.reconciling {
                                return;
                            }
                            if turn.saw_answer {
                                self.pending_turn = None;
                            } else {
                                self.restore_final_reply(&turn);
                            }
                        }
                        "Cancelled" => {
                            self.pending_turn = None;
                        }
                        _ => {}
                    }
                }
                self.turn_resumable =
                    !matches!(reason.as_str(), "Completed" | "EndTurn" | "Command" | "");
                self.finish_turn_stream();
                self.running = false;
                if let Some(loader) = &self.loader {
                    loader.borrow_mut().stop();
                }
                self.loader = None;
                if !self.turn_diffs.is_empty() {
                    let summary =
                        format_turn_diff_summary(&self.turn_diffs.clone(), self.color, false);
                    self.turn_diffs.clear();
                    self.write_log_line(&summary);
                } else {
                    self.sync_pi_status();
                }
            }
            "agent.error" => {
                let msg = dstr(&["message", "error"]).unwrap_or_else(|| "Agent error".to_string());
                self.pending_turn = None;
                self.turn_resumable = true;
                self.finish_turn_stream();
                self.running = false;
                if let Some(loader) = &self.loader {
                    loader.borrow_mut().stop();
                }
                self.loader = None;
                self.print_error_line(&format!("Error: {}", msg));
            }
            _ => {}
        }
    }

    fn finish_turn_stream(&mut self) {
        self.streaming_assistant_text.clear();
        self.assistant_text = None;
    }

    /// Recarrega a sessão atual do host após uma reconexão SSE, cobrindo
    /// eventos perdidos durante a queda (a view é refeita do histórico).
    fn resync_session_from_host(&mut self) {
        let session_id = self.session.id.clone();
        if session_id.is_empty() {
            return;
        }
        if let Ok(detail) = self.client.get_session(&session_id) {
            if detail.id == session_id {
                self.set_session(detail);
            }
        }
    }

    fn restore_final_reply(&mut self, turn: &PendingTurn) {
        if let Some(pending) = &mut self.pending_turn {
            pending.reconciling = true;
        }
        let Ok(detail) = self.client.get_session(&turn.session_id) else {
            return;
        };
        if self.closed {
            return;
        }
        let still_same = self
            .pending_turn
            .as_ref()
            .is_some_and(|t| t.session_id == turn.session_id && t.text == turn.text);
        if !still_same || turn.saw_answer {
            return;
        }
        let last_user = detail.messages.iter().rev().find(|m| m.role == "user");
        let final_msg = detail.messages.iter().rev().find(|m| m.role == "assistant");
        let (Some(last_user), Some(final_msg)) = (last_user, final_msg) else {
            return;
        };
        if last_user.text.trim() != turn.text.trim() {
            return;
        }
        if final_msg.text.trim().is_empty() {
            return;
        }
        if final_msg
            .blocks
            .as_ref()
            .is_some_and(|bs| bs.iter().any(|b| b.block_type == "tool_call"))
        {
            return;
        }
        let width = terminal_size().0;
        let lines = render_markdown(&final_msg.text, self.color, width);
        self.write_log_line(&lines.join("\n"));
    }

    // -- misc -----------------------------------------------------------------------------

    fn persist_preferences(&self) {
        if let Some(cb) = &self.on_preferences_changed {
            cb(WorkspacePreferences {
                model: Some(self.model.clone()),
                plan_mode: Some(self.plan_mode),
                goal: self.goal.clone(),
            });
        }
    }

    fn check_update_notice(&mut self) {
        // force=true: olhar o GitHub a cada abertura (o cache de 6h do
        // backend mostrava release antiga depois de vários pushes no dia).
        if let Some(status) =
            crate::update::fetch_backend_update_status(&self.client.base_url, true)
        {
            if status.update_available {
                if let Some(tag) = &status.tag {
                    let msg = format!("Update available: {} (run /update or ivvo update)", tag);
                    let colored = palette::dim(&msg, self.color);
                    // Desvio documentado: o TS usa console.log durante o
                    // alt-screen (posição dependente de timing e dessincronia
                    // do diff); aqui vai para o transcript, que rola junto.
                    self.write_log_line(&colored);
                }
            }
        }
    }
}

fn build_event_summary(data: &serde_json::Map<String, Value>) -> Option<Value> {
    if let Some(s) = data.get("summary") {
        return Some(s.clone());
    }
    let mut map = serde_json::Map::new();
    let mut any = false;
    for (out_key, keys) in [
        ("humanTitle", &["humanTitle", "human_title"][..]),
        (
            "humanDescription",
            &["humanDescription", "human_description"][..],
        ),
        ("target", &["target"][..]),
        ("riskLevel", &["riskLevel", "risk_level"][..]),
        ("diffStats", &["diffStats", "diff_stats"][..]),
    ] {
        for k in keys {
            if let Some(v) = data.get(*k) {
                map.insert(out_key.to_string(), v.clone());
                any = true;
                break;
            }
        }
    }
    if any {
        Some(Value::Object(map))
    } else {
        None
    }
}

fn merge_session_partial(
    current: &SessionDetail,
    partial: &serde_json::Map<String, Value>,
) -> SessionDetail {
    let mut base = serde_json::to_value(&current.summary).unwrap_or(Value::Null);
    if let Value::Object(base_map) = &mut base {
        for (k, v) in partial {
            if k == "messages" || k == "pendingApproval" || k == "pending_approval" {
                continue;
            }
            base_map.insert(k.clone(), v.clone());
        }
    }
    let summary: crate::backend_client::SessionSummary =
        serde_json::from_value(base).unwrap_or_else(|_| current.summary.clone());
    let mut merged = current.clone();
    merged.summary = summary;
    if let Some(Value::Array(msgs)) = partial.get("messages") {
        if let Ok(parsed) = serde_json::from_value::<Vec<crate::backend_client::SessionMessage>>(
            Value::Array(msgs.clone()),
        ) {
            merged.messages = parsed;
        }
    }
    if let Some(pa) = partial
        .get("pendingApproval")
        .or_else(|| partial.get("pending_approval"))
    {
        merged.pending_approval = serde_json::from_value(pa.clone()).ok();
    }
    merged
}

fn base64_of(data: &[u8]) -> String {
    crate::pi_tui::terminal_image::base64_encode(data)
}

#[test]
fn activity_tracks_parallel_calls_and_resets_on_exit() {
    use serde_json::json;
    fn update(activity: &mut TurnActivity, event: &str, data: &Value) {
        activity.update(event, data.as_object().unwrap_or(&Default::default()));
    }
    let mut activity = TurnActivity::default();
    assert_eq!(activity.label(), "Requesting...");
    update(&mut activity, "agent.started", &Value::Null);
    assert_eq!(activity.label(), "Thinking...");
    update(&mut activity, "assistant.delta", &json!({"text":"ok"}));
    assert_eq!(activity.label(), "Working...");
    update(
        &mut activity,
        "tool.called",
        &json!({"id":"a","name":"delegate"}),
    );
    assert_eq!(activity.label(), "Waiting for subagent...");
    update(
        &mut activity,
        "tool.called",
        &json!({"id":"b","name":"read_file"}),
    );
    assert_eq!(activity.label(), "Waiting for tool...");
    update(
        &mut activity,
        "tool.called",
        &json!({"id":"c","name":"mcp__docs__search"}),
    );
    update(&mut activity, "tool.result", &json!({"id":"b"}));
    assert_eq!(activity.label(), "Waiting for MCP...");
    update(&mut activity, "tool.result", &json!({"id":"c"}));
    assert_eq!(activity.label(), "Waiting for subagent...");
    update(&mut activity, "tool.result", &json!({"id":"a"}));
    assert_eq!(activity.label(), "Working...");
    update(&mut activity, "assistant.reasoning", &json!({"text":"x"}));
    assert_eq!(activity.label(), "Thinking...");
    update(&mut activity, "agent.finished", &Value::Null);
    assert_eq!(activity.label(), "Requesting...");
}

#[test]
fn escape_clears_loader_while_waiting_for_tool() {
    let mut app = IvvoTui::new(IvvoTuiOptions {
        client: Arc::new(IvvoBackendClient::new("http://127.0.0.1:0")),
        session: serde_json::from_value(serde_json::json!({"id":"test","state":"running"}))
            .unwrap(),
        cwd: ".".into(),
        model: "test".into(),
        approval_mode: ApprovalMode::Normal,
        models: vec![],
        git_branch: None,
        plan_mode: false,
        goal: None,
        on_preferences_changed: None,
        read_clipboard: None,
    });
    let _components = app.build_components(&Rc::downgrade(&app.inner));
    let mut inner = app.inner.borrow_mut();
    let mut parser = crate::backend_client::SseFrameParser::new();
    let events = parser.feed("event: tool.called\ndata: {\"id\":\"a\",\"name\":\"delegate\"}\n\n");
    inner.handle_realtime_event(&events[0]);
    assert!(inner.loader.is_some());
    assert_eq!(inner.activity.label(), "Waiting for subagent...");
    let flags = inner.render_flags.clone();
    let quit = inner.quit_flag.clone();
    inner.handle_pi_key("\x1b", &flags, &quit);
    assert!(!inner.running);
    assert!(inner.loader.is_none());
    assert_eq!(inner.activity.label(), "Requesting...");
}

#[test]
fn escape_scrolls_to_latest_before_cancelling_generation() {
    let mut app = IvvoTui::new(IvvoTuiOptions {
        client: Arc::new(IvvoBackendClient::new("http://127.0.0.1:0")),
        session: serde_json::from_value(serde_json::json!({"id":"test","state":"running"}))
            .unwrap(),
        cwd: ".".into(),
        model: "test".into(),
        approval_mode: ApprovalMode::Normal,
        models: vec![],
        git_branch: None,
        plan_mode: false,
        goal: None,
        on_preferences_changed: None,
        read_clipboard: None,
    });
    let _components = app.build_components(&Rc::downgrade(&app.inner));
    let mut inner = app.inner.borrow_mut();
    let mut parser = crate::backend_client::SseFrameParser::new();
    let events = parser.feed("event: tool.called\ndata: {\"id\":\"a\",\"name\":\"delegate\"}\n\n");
    inner.handle_realtime_event(&events[0]);
    assert!(inner.loader.is_some());

    // Simula o transcript rolado para cima (o hint "↓ Latest · Alt+B / Esc"
    // aparece justamente nesse estado).
    let scroll = inner.scroll.clone().expect("scroll view");
    scroll.borrow_mut().update_layout(200, 20);
    scroll.borrow_mut().scroll_by(-40);
    assert!(!scroll.borrow().is_at_end());

    let flags = inner.render_flags.clone();
    let quit = inner.quit_flag.clone();
    inner.handle_pi_key("\x1b", &flags, &quit);

    assert!(scroll.borrow().is_at_end(), "Esc deve voltar ao latest");
    assert!(inner.running, "Esc não deve cancelar a geração nesse caso");
    assert!(inner.loader.is_some(), "o loader da geração continua ativo");
    assert!(!inner.turn_resumable);
}
