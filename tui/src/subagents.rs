use std::cell::RefCell;
use std::rc::Rc;
use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant};

use serde::Deserialize;

use crate::backend_client::{BackendError, NovidiaBackendClient};
use crate::palette;
use crate::pi_tui::keybindings::KeybindingsManager;
use crate::pi_tui::keys::matches_key;
use crate::pi_tui::layout::LayoutCtx;
use crate::pi_tui::tui::{Component, InputContext};
use crate::pi_tui::utils::{truncate_to_width, wrap_text_with_ansi};

const REFRESH_INTERVAL: Duration = Duration::from_millis(750);

#[derive(Clone, Copy, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
enum Status {
    Running,
    Completed,
    Failed,
    Cancelled,
    Interrupted,
}

impl Status {
    fn label(self) -> &'static str {
        match self {
            Self::Running => "Em execução",
            Self::Completed => "Concluído",
            Self::Failed => "Falhou",
            Self::Cancelled => "Cancelado",
            Self::Interrupted => "Interrompido",
        }
    }
}

#[derive(Clone, Deserialize)]
pub(crate) struct Child {
    id: String,
    name: String,
    label: String,
    status: Status,
}

#[derive(Deserialize)]
pub(crate) struct Activity {
    status: Status,
    activity: String,
}

enum Update {
    List(Vec<Child>),
    Detail(Activity),
    Interrupted,
}

#[derive(Default)]
pub(crate) struct Panel {
    open: bool,
    children: Vec<Child>,
    loaded: bool,
    selected: usize,
    detail: Option<Child>,
    activity: String,
    scroll_back: usize,
    request: Option<mpsc::Receiver<Result<Update, BackendError>>>,
    next_refresh: Option<Instant>,
    interrupting: bool,
    interrupt_error: Option<String>,
    error: Option<String>,
}

impl Panel {
    pub(crate) fn is_open(&self) -> bool {
        self.open
    }

    pub(crate) fn open(&mut self) {
        self.open = true;
    }

    pub(crate) fn close(&mut self) {
        *self = Self::default();
    }

    fn reset_request(&mut self) {
        self.request = None;
        self.next_refresh = None;
        self.interrupting = false;
        self.interrupt_error = None;
        self.error = None;
    }

    pub(crate) fn handle_key(
        &mut self,
        data: &str,
        kb: &KeybindingsManager,
        client: &Arc<NovidiaBackendClient>,
        session_id: &str,
    ) {
        if matches_key(data, "escape") {
            if self.detail.take().is_some() {
                self.reset_request();
            } else {
                self.close();
            }
            return;
        }
        if let Some(child) = &self.detail {
            if kb.matches(data, "tui.subagents.interrupt")
                && child.status == Status::Running
                && !self.interrupting
            {
                let child_id = child.id.clone();
                self.reset_request();
                self.interrupting = true;
                self.send(client, session_id, move |client, session| {
                    client.interrupt_subagent(session, &child_id)?;
                    Ok(Update::Interrupted)
                });
            } else if matches_key(data, "up") {
                self.scroll_back = self.scroll_back.saturating_add(1);
            } else if matches_key(data, "down") {
                self.scroll_back = self.scroll_back.saturating_sub(1);
            } else if matches_key(data, "end") {
                self.scroll_back = 0;
            }
        } else if matches_key(data, "up") {
            self.selected = self.selected.saturating_sub(1);
        } else if matches_key(data, "down") {
            self.selected = (self.selected + 1).min(self.children.len().saturating_sub(1));
        } else if matches_key(data, "enter") {
            if let Some(child) = self.children.get(self.selected).cloned() {
                self.reset_request();
                self.detail = Some(child);
                self.activity.clear();
                self.scroll_back = 0;
            }
        }
        self.refresh(Instant::now(), client, session_id);
    }

    fn send(
        &mut self,
        client: &Arc<NovidiaBackendClient>,
        session_id: &str,
        request: impl FnOnce(&NovidiaBackendClient, &str) -> Result<Update, BackendError>
            + Send
            + 'static,
    ) {
        let (sender, receiver) = mpsc::channel();
        let client = client.clone();
        let session_id = session_id.to_owned();
        std::thread::spawn(move || {
            let _ = sender.send(request(&client, &session_id));
        });
        self.request = Some(receiver);
    }

    pub(crate) fn refresh(
        &mut self,
        now: Instant,
        client: &Arc<NovidiaBackendClient>,
        session_id: &str,
    ) -> bool {
        if !self.open {
            return false;
        }
        if let Some(receiver) = &self.request {
            let update = match receiver.try_recv() {
                Ok(update) => update.map_err(|error| error.to_string()),
                Err(mpsc::TryRecvError::Empty) => return false,
                Err(mpsc::TryRecvError::Disconnected) => {
                    Err("A conexão com o backend foi encerrada.".into())
                }
            };
            self.request = None;
            self.next_refresh = Some(now + REFRESH_INTERVAL);
            let interrupting = std::mem::take(&mut self.interrupting);
            match update {
                Ok(Update::List(children)) => {
                    let selected_id = self.children.get(self.selected).map(|child| &child.id);
                    self.selected = children
                        .iter()
                        .position(|child| Some(&child.id) == selected_id)
                        .unwrap_or_else(|| self.selected.min(children.len().saturating_sub(1)));
                    self.children = children;
                    self.loaded = true;
                    self.error = None;
                }
                Ok(Update::Detail(activity)) => {
                    if let Some(child) = &mut self.detail {
                        child.status = activity.status;
                    }
                    self.activity = activity.activity;
                    self.error = None;
                }
                Ok(Update::Interrupted) => self.next_refresh = None,
                Err(error) if interrupting => self.interrupt_error = Some(error),
                Err(error) => self.error = Some(error),
            }
            return true;
        }
        if self.next_refresh.is_some_and(|next| now < next) {
            return false;
        }
        if let Some(child) = &self.detail {
            let id = child.id.clone();
            self.send(client, session_id, move |client, session| {
                client.subagent_activity(session, &id).map(Update::Detail)
            });
        } else {
            self.send(client, session_id, |client, session| {
                client.list_subagents(session).map(Update::List)
            });
        }
        false
    }

    fn lines(&mut self, width: usize, height: usize, color: bool) -> Vec<String> {
        let visible = height.saturating_sub(3);
        let (title, mut body, hint) = if let Some(child) = &self.detail {
            let activity = clean(&self.activity, true);
            let wrapped = wrap_text_with_ansi(&activity, width.max(1));
            self.scroll_back = self.scroll_back.min(wrapped.len().saturating_sub(visible));
            let end = wrapped.len().saturating_sub(self.scroll_back);
            let body = if activity.is_empty() && child.status == Status::Running {
                vec!["Aguardando atividade…".into()]
            } else {
                wrapped[end.saturating_sub(visible)..end].to_vec()
            };
            let hint = if self.interrupting {
                "Enviando interrupção…  ·  Esc voltar"
            } else if child.status == Status::Running {
                "Ctrl+C interromper  ·  ↑↓ rolar  ·  Esc voltar"
            } else {
                "↑↓ rolar  ·  Esc voltar"
            };
            (
                format!(
                    "{}  ·  {}  ·  {}",
                    clean(&child.name, false),
                    clean(&child.label, false),
                    child.status.label()
                ),
                body,
                hint,
            )
        } else {
            let start = self.selected.saturating_sub(visible.saturating_sub(1));
            let body = if self.children.is_empty() {
                vec![if self.loaded {
                    "Nenhum subagente nesta sessão."
                } else {
                    "Buscando subagentes…"
                }
                .into()]
            } else {
                self.children
                    .iter()
                    .enumerate()
                    .skip(start)
                    .take(visible)
                    .map(|(index, child)| {
                        let selected = index == self.selected;
                        let marker = if selected { "›" } else { " " };
                        let row = format!(
                            "{marker} {}  ·  {}  ·  {}",
                            clean(&child.name, false),
                            child.status.label(),
                            clean(&child.label, false)
                        );
                        if selected {
                            palette::fg("accent", &row, color)
                        } else {
                            row
                        }
                    })
                    .collect()
            };
            (
                "Subagentes".into(),
                body,
                "↑↓ selecionar  ·  Enter acompanhar  ·  Esc voltar",
            )
        };
        let notice = self
            .interrupt_error
            .as_ref()
            .or(self.error.as_ref())
            .map(|error| palette::fg("warm", &clean(error, false), color))
            .unwrap_or_default();
        body.truncate(visible);
        let mut lines = vec![palette::fg("accent", &title, color), notice];
        lines.extend(body);
        lines.resize(height.saturating_sub(1).max(lines.len()), String::new());
        lines.push(palette::dim(hint, color));
        lines
            .into_iter()
            .take(height)
            .map(|line| truncate_to_width(&line, width, "…", false))
            .collect()
    }
}

fn clean(text: &str, multiline: bool) -> String {
    crate::format::strip_ansi(text)
        .chars()
        .filter(|character| !character.is_control() || (multiline && *character == '\n'))
        .collect()
}

pub(crate) struct Layout {
    pub(crate) chat: Box<dyn Component>,
    pub(crate) panel: Rc<RefCell<Panel>>,
    pub(crate) color: bool,
}

impl Component for Layout {
    fn render(&mut self, width: usize) -> Vec<String> {
        self.chat.render(width)
    }

    fn paint_layout(
        &mut self,
        ctx: &mut LayoutCtx,
        x: usize,
        y: usize,
        width: usize,
        height: usize,
    ) {
        let mut panel = self.panel.borrow_mut();
        if panel.is_open() {
            for (offset, line) in panel.lines(width, height, self.color).iter().enumerate() {
                ctx.paint_line(x, y + offset, line);
            }
        } else {
            self.chat.paint_layout(ctx, x, y, width, height);
        }
    }

    fn invalidate(&mut self) {
        self.chat.invalidate();
    }

    fn tick(&mut self, now: Instant, ctx: &InputContext) -> bool {
        self.chat.tick(now, ctx)
    }

    fn children_mut(&mut self) -> Vec<&mut dyn Component> {
        vec![self.chat.as_mut()]
    }

    fn children_ref(&self) -> Vec<&dyn Component> {
        vec![self.chat.as_ref()]
    }
}
