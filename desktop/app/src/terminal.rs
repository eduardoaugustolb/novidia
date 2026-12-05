use std::sync::{Arc, Mutex};
use std::time::Duration;

use novidia_terminal::{BackendPreference, TerminalConfig, TerminalSession};

/// Estado compartilhado entre a thread do terminal e a interface.
#[derive(Default)]
pub struct TerminalState {
    /// Linhas atuais da tela do terminal.
    pub lines: Vec<String>,
    /// Mensagem de erro ou status do backend.
    pub status: Option<String>,
}

/// Comando enviado do app para a thread do terminal.
pub enum TerminalCommand {
    /// Escreve uma linha no terminal.
    Input(String),
    /// Encerra o terminal.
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
}

impl TerminalHandle {
    /// Envia uma linha para o terminal.
    pub fn send(&self, command: TerminalCommand) -> bool {
        self.sender.send(command).is_ok()
    }

    /// Snapshot das linhas atuais.
    pub fn snapshot(&self) -> (Vec<String>, Option<String>) {
        match self.state.lock() {
            Ok(state) => (state.lines.clone(), state.status.clone()),
            Err(poisoned) => {
                let state = poisoned.into_inner();
                (state.lines.clone(), state.status.clone())
            }
        }
    }
}

/// Sobe um shell interativo em uma thread dedicada com runtime tokio.
///
/// O retorno imediato permite que a interface continue responsiva; a saída do
/// terminal é publicada no `Arc<Mutex<TerminalState>>`.
pub fn spawn_shell(cwd: Option<std::path::PathBuf>) -> Result<TerminalHandle, String> {
    let (command_tx, command_rx) = std::sync::mpsc::channel::<TerminalCommand>();
    let state = Arc::new(Mutex::new(TerminalState::default()));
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
                    guard.status = Some(format!("falha ao iniciar o runtime: {}", error));
                }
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

            let mut config = TerminalConfig::new("/bin/bash")
                .args(["-i"])
                .backend(BackendPreference::Auto);
            if let Some(cwd) = cwd {
                config = config.cwd(cwd);
            }

            let session = match TerminalSession::spawn(config).await {
                Ok(session) => session,
                Err(error) => {
                    if let Ok(mut guard) = thread_state.lock() {
                        guard.status = Some(format!("falha ao abrir o terminal: {}", error));
                    }
                    return;
                }
            };
            if let Ok(mut guard) = thread_backend.lock() {
                *guard = Some(session.backend_name().to_string());
            }

            loop {
                tokio::select! {
                    command = tokio_rx.recv() => {
                        match command {
                            Some(TerminalCommand::Input(text)) => {
                                if session.write_line(&text).await.is_err() {
                                    break;
                                }
                            }
                            Some(TerminalCommand::Quit) | None => {
                                let _ = session.terminate().await;
                                break;
                            }
                        }
                    }
                    output = session.read() => {
                        match output {
                            Some(output) => {
                                if let Ok(mut guard) = thread_state.lock() {
                                    guard.lines = session.screen();
                                    if let Some(status) = guard.status.clone() {
                                        if status.contains("saiu") {
                                            guard.status = Some(status);
                                        }
                                    }
                                }
                                let _ = output;
                            }
                            None => break,
                        }
                    }
                }
            }

            if let Ok(mut guard) = thread_state.lock() {
                guard.status = Some("terminal encerrado".to_string());
                guard.lines = session.screen();
            }
        });
    });

    Ok(TerminalHandle {
        sender: command_tx,
        state,
        backend,
    })
}

/// Intervalo de atualização da leitura do terminal.
pub const REFRESH: Duration = Duration::from_millis(150);
