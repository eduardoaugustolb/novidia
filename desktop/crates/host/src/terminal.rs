//! Registro de terminais do host.
//!
//! As sessões terminais vivem em memória: cada uma guarda o processo
//! (`novidia_terminal`), um buffer de saída com cursor monotônico e o
//! diretório de trabalho. Sessões mortas são removidas quando o limite de
//! sessões simultâneas é atingido.

use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

pub use novidia_terminal::TerminalOwner;
use novidia_terminal::{
    BackendPreference, SessionStatus, TerminalConfig, TerminalError, TerminalSession,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::error::HostError;

/// Limite padrão de terminais simultâneos.
pub const DEFAULT_MAX_TERMINALS: usize = 8;
/// Quantidade de chunks de saída mantidos por terminal.
pub const MAX_BUFFERED_CHUNKS: usize = 4096;

/// Corpo aceito por `POST /terminals`.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CreateTerminalRequest {
    /// Comando executado.
    pub command: String,
    /// Argumentos do comando.
    #[serde(default)]
    pub args: Vec<String>,
    /// Diretório de trabalho, relativo ao workspace.
    pub cwd: Option<String>,
    /// Raiz absoluta de um workspace registrado; `cwd` é relativo a ela.
    #[serde(default)]
    pub root: Option<String>,
    /// Largura inicial do terminal.
    pub cols: Option<u16>,
    /// Altura inicial do terminal.
    pub rows: Option<u16>,
    /// Dono do terminal (`user` ou `agent`).
    #[serde(default)]
    pub owner: TerminalOwner,
}

/// Resumo de um terminal.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TerminalSummary {
    /// Identificador do terminal.
    pub id: String,
    /// Backend usado (`pty` ou `pipe`).
    pub backend: String,
    /// Identificador do processo, quando disponível.
    pub pid: Option<i32>,
    /// `running` ou `exited`.
    pub status: String,
    /// Diretório de trabalho.
    pub cwd: String,
    /// Dono do terminal (`user` ou `agent`).
    pub owner: TerminalOwner,
}

/// Alias compatível para metadados de terminal.
pub type TerminalInfo = TerminalSummary;

/// Um chunk de saída do terminal.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OutputChunk {
    /// Cursor monotônico do chunk.
    pub seq: u64,
    /// Texto produzido pelo processo.
    pub text: String,
}

/// Resposta de `GET /terminals/{id}/output`.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TerminalOutputResponse {
    /// Cursor da última saída conhecida.
    pub seq: u64,
    /// Chunks posteriores ao cursor pedido.
    pub chunks: Vec<OutputChunk>,
    /// Tela renderizada do terminal.
    pub screen: Vec<String>,
    /// `running` ou `exited`.
    pub status: String,
}

/// Uma sessão terminal registrada.
#[derive(Clone)]
pub struct TerminalEntry {
    /// Identificador do terminal.
    pub id: String,
    /// Sessão do processo.
    pub session: Arc<TerminalSession>,
    /// Diretório de trabalho.
    pub cwd: PathBuf,
    /// Dono do terminal (`user` ou `agent`).
    pub owner: TerminalOwner,
    /// Buffer de saída compartilhado com a tarefa leitora.
    pub chunks: Arc<Mutex<VecDeque<OutputChunk>>>,
    /// Cursor compartilhado com a tarefa leitora.
    pub next_seq: Arc<AtomicU64>,
}

impl TerminalEntry {
    /// Resumo público da sessão.
    pub fn summary(&self) -> TerminalSummary {
        TerminalSummary {
            id: self.id.clone(),
            backend: self.session.backend_name().to_string(),
            pid: self.session.pid(),
            status: status_name(&self.session.status()).to_string(),
            cwd: self.cwd.to_string_lossy().into_owned(),
            owner: self.owner,
        }
    }

    /// Estado textual da sessão.
    pub fn status(&self) -> &'static str {
        status_name(&self.session.status())
    }

    /// Cursor da última saída conhecida.
    pub fn current_seq(&self) -> u64 {
        self.next_seq.load(Ordering::SeqCst)
    }

    /// Chunks posteriores a `since`.
    pub fn chunks_after(&self, since: Option<u64>) -> Vec<OutputChunk> {
        let chunks = self
            .chunks
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        chunks
            .iter()
            .filter(|chunk| since.is_none_or(|cursor| chunk.seq > cursor))
            .cloned()
            .collect()
    }
}

/// Callback opcional disparado em eventos de saída e encerramento de terminais.
pub type TerminalEventCallback = Arc<dyn Fn(&str, Value) + Send + Sync>;

/// Registro de sessões terminais.
pub struct TerminalRegistry {
    sessions: tokio::sync::Mutex<HashMap<String, TerminalEntry>>,
    max_sessions: usize,
    event_callback: Mutex<Option<TerminalEventCallback>>,
}

impl TerminalRegistry {
    /// Cria um registro com limite de sessões simultâneas.
    pub fn new(max_sessions: usize) -> Self {
        Self {
            sessions: tokio::sync::Mutex::new(HashMap::new()),
            max_sessions: max_sessions.max(1),
            event_callback: Mutex::new(None),
        }
    }

    /// Configura um callback disparado em eventos `terminal.output` e `terminal.exited`.
    pub fn set_event_callback(&self, callback: TerminalEventCallback) {
        let mut guard = self
            .event_callback
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        *guard = Some(callback);
    }

    fn event_callback(&self) -> Option<TerminalEventCallback> {
        self.event_callback
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }

    /// Limite de sessões simultâneas.
    pub fn max_sessions(&self) -> usize {
        self.max_sessions
    }

    /// Cria e registra uma sessão terminal.
    pub async fn create(
        &self,
        request: CreateTerminalRequest,
        cwd: PathBuf,
    ) -> Result<TerminalEntry, HostError> {
        if request.command.trim().is_empty() {
            return Err(HostError::Invalid("comando vazio".to_string()));
        }
        let mut sessions = self.sessions.lock().await;
        sessions.retain(|_, entry| matches!(entry.session.status(), SessionStatus::Running));
        if sessions.len() >= self.max_sessions {
            let limit = self.max_sessions;
            return Err(HostError::TooManyRequests(format!(
                "limite de {limit} terminais simultâneos atingido"
            )));
        }
        let rows = request.rows.unwrap_or(40);
        let cols = request.cols.unwrap_or(160);
        if rows == 0 || cols == 0 {
            return Err(HostError::Invalid(
                "cols e rows devem ser maiores que zero".to_string(),
            ));
        }
        let owner = request.owner;
        let config = TerminalConfig::new(request.command.clone())
            .args(&request.args)
            .cwd(&cwd)
            .size(rows, cols)
            .owner(owner)
            .backend(BackendPreference::Auto);
        let session = TerminalSession::spawn(config)
            .await
            .map_err(map_terminal_error)?;
        let session = Arc::new(session);
        let id = uuid::Uuid::new_v4().to_string();
        let chunks: Arc<Mutex<VecDeque<OutputChunk>>> = Arc::new(Mutex::new(VecDeque::new()));
        let next_seq = Arc::new(AtomicU64::new(0));
        spawn_reader(
            id.clone(),
            owner,
            session.clone(),
            chunks.clone(),
            next_seq.clone(),
            self.event_callback(),
        );
        let entry = TerminalEntry {
            id: id.clone(),
            session,
            cwd,
            owner,
            chunks,
            next_seq,
        };
        sessions.insert(id, entry.clone());
        Ok(entry)
    }

    /// Devolve uma sessão registrada.
    pub async fn get(&self, id: &str) -> Result<TerminalEntry, HostError> {
        let sessions = self.sessions.lock().await;
        sessions
            .get(id)
            .cloned()
            .ok_or_else(|| HostError::NotFound(format!("terminal {id}")))
    }

    /// Lista as sessões registradas.
    pub async fn list(&self) -> Vec<TerminalSummary> {
        let sessions = self.sessions.lock().await;
        let mut summaries: Vec<TerminalSummary> =
            sessions.values().map(TerminalEntry::summary).collect();
        summaries.sort_by(|left, right| left.id.cmp(&right.id));
        summaries
    }

    /// Remove as sessões mortas do registro.
    pub async fn prune(&self) {
        let mut sessions = self.sessions.lock().await;
        sessions.retain(|_, entry| matches!(entry.session.status(), SessionStatus::Running));
    }
}

fn spawn_reader(
    id: String,
    owner: TerminalOwner,
    session: Arc<TerminalSession>,
    chunks: Arc<Mutex<VecDeque<OutputChunk>>>,
    next_seq: Arc<AtomicU64>,
    callback: Option<TerminalEventCallback>,
) {
    tokio::spawn(async move {
        while let Some(output) = session.read().await {
            let seq = next_seq.fetch_add(1, Ordering::SeqCst) + 1;
            let text = output.text;
            {
                let mut buffer = chunks
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                buffer.push_back(OutputChunk {
                    seq,
                    text: text.clone(),
                });
                while buffer.len() > MAX_BUFFERED_CHUNKS {
                    buffer.pop_front();
                }
            }
            if let Some(cb) = &callback {
                cb(
                    "terminal.output",
                    json!({
                        "id": id,
                        "seq": seq,
                        "owner": owner,
                        "text": text,
                    }),
                );
            }
        }
        if let Some(cb) = &callback {
            let exit = session.wait_exit().await.ok();
            cb(
                "terminal.exited",
                json!({
                    "id": id,
                    "owner": owner,
                    "code": exit.and_then(|status| status.code),
                    "signal": exit.and_then(|status| status.signal),
                }),
            );
        }
    });
}

fn status_name(status: &SessionStatus) -> &'static str {
    match status {
        SessionStatus::Running => "running",
        SessionStatus::Exited(_) => "exited",
    }
}

/// Se a sessão ainda está em execução.
pub(crate) fn session_is_running(session: &TerminalSession) -> bool {
    matches!(session.status(), SessionStatus::Running)
}

/// Converte um erro do crate de terminal em erro do host.
pub(crate) fn map_terminal_error(error: TerminalError) -> HostError {
    match error {
        TerminalError::InvalidConfig(message) => HostError::Invalid(message),
        TerminalError::Closed => HostError::Conflict("terminal já encerrado".to_string()),
        TerminalError::BackendUnavailable { backend, reason } => HostError::Unavailable(format!(
            "backend de terminal `{backend}` indisponível: {reason}"
        )),
        TerminalError::NoBackendAvailable => {
            HostError::Unavailable("nenhum backend de terminal disponível".to_string())
        }
        other => HostError::Internal(other.to_string()),
    }
}
