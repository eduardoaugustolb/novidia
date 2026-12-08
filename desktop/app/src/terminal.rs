use std::sync::{Arc, Mutex};
use std::time::Duration;

use novidia_terminal::{BackendPreference, TerminalConfig, TerminalOwner, TerminalSession};
use tokio::sync::watch;

const MAX_VISIBLE_SCROLLBACK: usize = 400;

/// Estado compartilhado entre a thread do terminal e a interface.
#[derive(Default)]
pub struct TerminalState {
    /// Linhas visíveis limitadas do terminal (`visible_window(400)`).
    pub lines: Vec<String>,
    /// Posição do cursor `(row, col)` relativa à tela ativa.
    pub cursor: (usize, usize),
    /// Indica se o cursor está visível (`?25h`/`?25l`).
    pub cursor_visible: bool,
    /// Indica se bracketed paste (`?2004h`) está ativo no PTY.
    pub bracketed_paste: bool,
    /// Revisão monotônica do parser ANSI.
    pub revision: u64,
    /// Mensagem de erro ou status exibida no rodapé do terminal.
    pub status: Option<String>,
    /// Aviso único de encerramento inesperado (consumido uma única vez pela UI).
    pub exit_notice: Option<String>,
    /// Indica se o processo ainda está em execução.
    pub running: bool,
    /// Dono desta sessão (`User` ou `Agent`).
    pub owner: TerminalOwner,
}

/// Snapshot leve para renderização rápida do terminal na UI.
#[derive(Clone, Debug, Default)]
pub struct TerminalSnapshot {
    pub lines: Vec<String>,
    pub cursor: (usize, usize),
    pub cursor_visible: bool,
    pub bracketed_paste: bool,
    pub revision: u64,
    pub status: Option<String>,
    pub running: bool,
}

/// Comando enviado do app para a thread do terminal.
pub enum TerminalCommand {
    /// Escreve uma linha no terminal.
    Input(String),
    /// Escreve bytes brutos (teclas, atalhos ANSI) no terminal.
    Bytes(Vec<u8>),
    /// Redimensiona o PTY e o parser ANSI.
    Resize { rows: u16, cols: u16 },
    /// Envia Ctrl+C (SIGINT) ao processo em execução.
    Interrupt,
    /// Limpa o histórico de scrollback e envia Ctrl+L.
    Clear,
    /// Encerra o terminal intencionalmente.
    Quit,
}

/// Ponte para o processo de terminal em execução.
pub struct TerminalHandle {
    /// Sender para os comandos da interface.
    pub sender: std::sync::mpsc::Sender<TerminalCommand>,
    /// Estado compartilhado (linhas e status).
    pub state: Arc<Mutex<TerminalState>>,
    /// Backend efetivamente usado (`pty` ou `pipe`).
    pub backend: Arc<Mutex<Option<String>>>,
    /// Canal de wakeup imediato sempre que houver saída ou mudança de estado.
    wake_rx: watch::Receiver<u64>,
}

impl TerminalHandle {
    /// Envia um comando para o terminal.
    pub fn send(&self, command: TerminalCommand) -> bool {
        self.sender.send(command).is_ok()
    }

    /// Solicita o redimensionamento do PTY.
    pub fn resize(&self, rows: u16, cols: u16) -> bool {
        if rows == 0 || cols == 0 {
            return false;
        }
        self.send(TerminalCommand::Resize { rows, cols })
    }

    /// Inscreve um receptor assíncrono para acordar a UI imediatamente ao chegar saída do PTY.
    pub fn subscribe_wake(&self) -> watch::Receiver<u64> {
        self.wake_rx.clone()
    }

    /// Snapshot compatível das linhas atuais e status.
    pub fn snapshot(&self) -> (Vec<String>, Option<String>) {
        match self.state.lock() {
            Ok(state) => (state.lines.clone(), state.status.clone()),
            Err(poisoned) => {
                let state = poisoned.into_inner();
                (state.lines.clone(), state.status.clone())
            }
        }
    }

    /// Snapshot completo incluindo cursor, revisão e flags do PTY.
    pub fn snapshot_window(&self) -> TerminalSnapshot {
        let guard = match self.state.lock() {
            Ok(state) => state,
            Err(poisoned) => poisoned.into_inner(),
        };
        TerminalSnapshot {
            lines: guard.lines.clone(),
            cursor: guard.cursor,
            cursor_visible: guard.cursor_visible,
            bracketed_paste: guard.bracketed_paste,
            revision: guard.revision,
            status: guard.status.clone(),
            running: guard.running,
        }
    }

    /// Indica se bracketed paste está ativo no terminal atual.
    pub fn bracketed_paste(&self) -> bool {
        match self.state.lock() {
            Ok(state) => state.bracketed_paste,
            Err(poisoned) => poisoned.into_inner().bracketed_paste,
        }
    }

    /// Consome o aviso único de encerramento do terminal (retorna `Some` no máximo uma vez).
    pub fn take_exit_notice(&self) -> Option<String> {
        match self.state.lock() {
            Ok(mut state) => state.exit_notice.take(),
            Err(poisoned) => poisoned.into_inner().exit_notice.take(),
        }
    }
}

/// Sobe um shell interativo em uma thread dedicada com runtime tokio.
///
/// O retorno imediato permite que a interface continue responsiva; a saída do
/// terminal é publicada no `Arc<Mutex<TerminalState>>` e sinalizada pelo canal de wakeup.
pub fn spawn_shell(cwd: Option<std::path::PathBuf>) -> Result<TerminalHandle, String> {
    spawn_shell_with_size(cwd, 40, 160)
}

/// Sobe um shell interativo com dimensões iniciais explícitas (`rows`, `cols`).
pub fn spawn_shell_with_size(
    cwd: Option<std::path::PathBuf>,
    rows: u16,
    cols: u16,
) -> Result<TerminalHandle, String> {
    let (command_tx, command_rx) = std::sync::mpsc::channel::<TerminalCommand>();
    let (wake_tx, wake_rx) = watch::channel::<u64>(0);
    let state = Arc::new(Mutex::new(TerminalState {
        owner: TerminalOwner::User,
        cursor_visible: true,
        ..Default::default()
    }));
    let backend = Arc::new(Mutex::new(None));

    let thread_state = state.clone();
    let thread_backend = backend.clone();
    std::thread::spawn(move || {
        let runtime = match tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
        {
            Ok(runtime) => runtime,
            Err(error) => {
                if let Ok(mut guard) = thread_state.lock() {
                    let msg = format!("falha ao iniciar o runtime: {}", error);
                    guard.status = Some(msg.clone());
                    guard.exit_notice = Some(msg);
                }
                let _ = wake_tx.send(1);
                return;
            }
        };

        runtime.block_on(async move {
            let (tokio_tx, mut tokio_rx) =
                tokio::sync::mpsc::unbounded_channel::<TerminalCommand>();
            std::thread::spawn(move || {
                while let Ok(command) = command_rx.recv() {
                    if tokio_tx.send(command).is_err() {
                        break;
                    }
                }
            });

            let shell_program = std::env::var("SHELL")
                .ok()
                .filter(|s| !s.trim().is_empty() && std::path::Path::new(s.trim()).exists())
                .unwrap_or_else(|| "/bin/bash".to_string());
            let mut config = TerminalConfig::new(shell_program)
                .args(["-i"])
                .size(rows.max(4), cols.max(20))
                .owner(TerminalOwner::User)
                .backend(BackendPreference::Auto);
            if let Some(cwd) = cwd {
                config = config.cwd(cwd);
            }

            let session = match TerminalSession::spawn(config).await {
                Ok(session) => session,
                Err(error) => {
                    if let Ok(mut guard) = thread_state.lock() {
                        let msg = format!("falha ao abrir o terminal: {}", error);
                        guard.status = Some(msg.clone());
                        guard.exit_notice = Some(msg);
                    }
                    let _ = wake_tx.send(1);
                    return;
                }
            };
            if let Ok(mut guard) = thread_backend.lock() {
                *guard = Some(session.backend_name().to_string());
            }
            let mut wake_seq: u64 = 1;
            sync_state_from_session(&thread_state, &session, true);
            let _ = wake_tx.send(wake_seq);

            let mut intentional_quit = false;
            loop {
                tokio::select! {
                    command = tokio_rx.recv() => {
                        match command {
                            Some(TerminalCommand::Input(text)) => {
                                if session.write_line(&text).await.is_err() {
                                    break;
                                }
                            }
                            Some(TerminalCommand::Bytes(bytes)) => {
                                if session.write(&bytes).await.is_err() {
                                    break;
                                }
                            }
                            Some(TerminalCommand::Resize { rows, cols }) => {
                                if session.resize(rows.max(4), cols.max(20)).is_ok() {
                                    sync_state_from_session(&thread_state, &session, true);
                                    wake_seq = wake_seq.wrapping_add(1);
                                    let _ = wake_tx.send(wake_seq);
                                }
                            }
                            Some(TerminalCommand::Interrupt) => {
                                let _ = session.write(b"\x03").await;
                            }
                            Some(TerminalCommand::Clear) => {
                                session.clear_scrollback();
                                let _ = session.write(b"\x0c").await;
                                sync_state_from_session(&thread_state, &session, true);
                                wake_seq = wake_seq.wrapping_add(1);
                                let _ = wake_tx.send(wake_seq);
                            }
                            Some(TerminalCommand::Quit) | None => {
                                intentional_quit = true;
                                let _ = session.terminate().await;
                                break;
                            }
                        }
                    }
                    output = session.read() => {
                        match output {
                            Some(_output) => {
                                // Drena chunks já enfileirados antes de atualizar o snapshot uma única vez.
                                while session.try_read().is_some() {}
                                sync_state_from_session(&thread_state, &session, true);
                                wake_seq = wake_seq.wrapping_add(1);
                                let _ = wake_tx.send(wake_seq);
                            }
                            None => break,
                        }
                    }
                }
            }

            {
                let mut guard = match thread_state.lock() {
                    Ok(guard) => guard,
                    Err(poisoned) => poisoned.into_inner(),
                };
                guard.running = false;
                guard.status = Some("terminal encerrado".to_string());
                if guard.owner == TerminalOwner::User && !intentional_quit {
                    guard.exit_notice = Some("terminal encerrado".to_string());
                }
                guard.lines = collect_visible_window(&session);
                guard.cursor = session.cursor_position();
                guard.cursor_visible = session.cursor_visible();
                guard.bracketed_paste = session.bracketed_paste();
                guard.revision = session.revision();
            }
            wake_seq = wake_seq.wrapping_add(1);
            let _ = wake_tx.send(wake_seq);
        });
    });

    Ok(TerminalHandle {
        sender: command_tx,
        state,
        backend,
        wake_rx,
    })
}

fn sync_state_from_session(
    state: &Arc<Mutex<TerminalState>>,
    session: &TerminalSession,
    running: bool,
) {
    let lines = collect_visible_window(session);
    let cursor = session.cursor_position();
    let cursor_visible = session.cursor_visible();
    let bracketed_paste = session.bracketed_paste();
    let revision = session.revision();
    let mut guard = match state.lock() {
        Ok(guard) => guard,
        Err(poisoned) => poisoned.into_inner(),
    };
    guard.running = running;
    guard.owner = session.owner();
    guard.lines = lines;
    guard.cursor = cursor;
    guard.cursor_visible = cursor_visible;
    guard.bracketed_paste = bracketed_paste;
    guard.revision = revision;
}

/// Janela visível limitada (`visible_window(400)`) removendo linhas vazias no rodapé após o cursor.
fn collect_visible_window(session: &TerminalSession) -> Vec<String> {
    let mut lines = session.visible_window(MAX_VISIBLE_SCROLLBACK);
    while lines.last().is_some_and(|line| line.trim().is_empty()) {
        lines.pop();
    }
    lines
}

/// Intervalo de coalescência de quadros da UI do terminal (~60 fps).
pub const REFRESH: Duration = Duration::from_millis(16);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exit_notice_is_consumed_once_and_never_repeats() {
        let (tx, _rx) = std::sync::mpsc::channel();
        let (_wake_tx, wake_rx) = watch::channel(0);
        let state = Arc::new(Mutex::new(TerminalState {
            status: Some("terminal encerrado".to_string()),
            exit_notice: Some("terminal encerrado".to_string()),
            owner: TerminalOwner::User,
            ..Default::default()
        }));
        let handle = TerminalHandle {
            sender: tx,
            state,
            backend: Arc::new(Mutex::new(None)),
            wake_rx,
        };

        assert_eq!(
            handle.take_exit_notice().as_deref(),
            Some("terminal encerrado")
        );
        assert!(handle.take_exit_notice().is_none());
        assert!(handle.take_exit_notice().is_none());
    }
}
