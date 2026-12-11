//! Sinal de cancelamento — equivalente ao `AbortSignal` do TS para o port.
//!
//! Guarda dono de um estado abortado opcionalmente com uma razão
//! `UpstreamError` (timeout do orquestrador, erro propagado, etc.).

use crate::proxy::errors::UpstreamError;
use std::sync::{Arc, Mutex};
use tokio::sync::Notify;

#[derive(Debug)]
struct SignalState {
    aborted: bool,
    reason: Option<UpstreamError>,
}

#[derive(Debug, Clone)]
pub struct AbortSignal {
    state: Arc<Mutex<SignalState>>,
    notify: Arc<Notify>,
}

impl Default for AbortSignal {
    fn default() -> Self {
        Self::new()
    }
}

impl AbortSignal {
    pub fn new() -> Self {
        AbortSignal {
            state: Arc::new(Mutex::new(SignalState { aborted: false, reason: None })),
            notify: Arc::new(Notify::new()),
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
        {
            let mut st = self.state.lock().unwrap();
            if st.aborted {
                return;
            }
            st.aborted = true;
            st.reason = reason;
        }
        self.notify.notify_waiters();
    }

    pub async fn wait_aborted(&self) {
        if self.aborted() {
            return;
        }
        self.notify.notified().await;
    }
    /// Futuro de abort que pode ser registrado (enable) antes de soltar o
    /// lock do chamador, evitando perder o wake entre checar e esperar.
    pub fn notify(&self) -> Arc<Notify> {
        self.notify.clone()
    }

    /// `AbortSignal.any([...])` do TS: aborta quando qualquer fonte aborta,
    /// propagando a razão da primeira.
    pub fn any(sources: &[AbortSignal]) -> AbortSignal {
        let combined = AbortSignal::new();
        for source in sources {
            if source.aborted() {
                combined.abort_with(source.reason());
                return combined;
            }
            let combined2 = combined.clone();
            let source2 = source.clone();
            tokio::spawn(async move {
                source2.wait_aborted().await;
                combined2.abort_with(source2.reason());
            });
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
