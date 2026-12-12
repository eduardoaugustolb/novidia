//! Sinal de cancelamento — equivalente ao `AbortSignal` do TS para o port.
//!
//! Guarda dono de um estado abortado opcionalmente com uma razão
//! `UpstreamError` (timeout do orquestrador, erro propagado, etc.).

use crate::proxy::errors::UpstreamError;
use std::sync::{Arc, Mutex};
use tokio::sync::Notify;

#[derive(Debug)]
struct SignalState {
    children: Vec<std::sync::Weak<Mutex<SignalState>>>,
    notify: Arc<Notify>,
    aborted: bool,
    reason: Option<UpstreamError>,
}

#[derive(Debug, Clone)]
pub struct AbortSignal {
    state: Arc<Mutex<SignalState>>,
    parents: Arc<Vec<AbortSignal>>,
}

impl Default for AbortSignal {
    fn default() -> Self {
        Self::new()
    }
}

impl AbortSignal {
    pub fn new() -> Self {
        AbortSignal {
            state: Arc::new(Mutex::new(SignalState {
                children: Vec::new(),
                notify: Arc::new(Notify::new()),
                aborted: false,
                reason: None,
            })),
            parents: Arc::new(Vec::new()),
        }
    }

    pub fn none_aborted() -> AbortSignal {
        AbortSignal::new()
    }

    pub fn aborted(&self) -> bool {
        self.state.lock().unwrap().aborted
    }

    pub fn reason(&self) -> Option<UpstreamError> {
        self.state.lock().unwrap().reason.clone()
    }

    pub fn abort(&self) {
        self.abort_with(None);
    }

    pub fn abort_with(&self, reason: Option<UpstreamError>) {
        let mut pending = vec![self.state.clone()];
        while let Some(state) = pending.pop() {
            let mut st = state.lock().unwrap();
            if st.aborted {
                continue;
            }
            st.aborted = true;
            st.reason = reason.clone();
            pending.extend(st.children.drain(..).filter_map(|child| child.upgrade()));
            st.notify.notify_waiters();
        }
    }

    pub async fn wait_aborted(&self) {
        let notify = self.notify();
        let notified = notify.notified();
        if !self.aborted() {
            notified.await;
        }
    }
    /// Futuro de abort que pode ser registrado (enable) antes de soltar o
    /// lock do chamador, evitando perder o wake entre checar e esperar.
    pub fn notify(&self) -> Arc<Notify> {
        self.state.lock().unwrap().notify.clone()
    }

    /// `AbortSignal.any([...])` do TS: aborta quando qualquer fonte aborta,
    /// propagando a razão da primeira.
    pub fn any(sources: &[AbortSignal]) -> AbortSignal {
        // Keep intermediate signals alive without spawning a task per source.
        let mut combined = AbortSignal::new();
        combined.parents = Arc::new(sources.to_vec());
        for source in sources {
            let mut state = source.state.lock().unwrap();
            if state.aborted {
                combined.abort_with(state.reason.clone());
                break;
            }
            state.children.retain(|child| child.strong_count() > 0);
            state.children.push(Arc::downgrade(&combined.state));
        }
        combined
    }
}

/// `abortError(signal)` do TS.
pub fn abort_error(signal: &AbortSignal) -> UpstreamError {
    if let Some(reason) = signal.reason() {
        if reason.failure_hint_is_stall() {
            return reason;
        }
        if reason.status() != 499 {
            return reason;
        }
    }
    UpstreamError::new(499, "O cliente cancelou a requisição.".to_string())
}

/// Dorme `ms` ou até o sinal abortar (equivalente ao `sleep(ms, signal)`).
pub async fn sleep_ms(ms: i64, signal: &AbortSignal) -> Result<(), UpstreamError> {
    if signal.aborted() {
        return Err(abort_error(signal));
    }
    if ms <= 0 {
        return Ok(());
    }
    tokio::select! {
        biased;
        () = signal.wait_aborted() => Err(abort_error(signal)),
        () = tokio::time::sleep(std::time::Duration::from_millis(ms as u64)) => Ok(()),
    }
}
