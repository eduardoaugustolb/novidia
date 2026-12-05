//! Token de cancelamento cooperative, compartilhado entre subagentes,
//! workflows e agendamentos.

use std::sync::Arc;

use tokio::sync::watch;

/// Sinal cooperative de cancelamento.
///
/// O token é clonável: todas as cópias observam o mesmo evento. O cancelamento
/// é permanente e idempotente.
#[derive(Clone, Debug)]
pub struct CancelToken {
    tx: Arc<watch::Sender<bool>>,
}

impl CancelToken {
    /// Cria um token ainda não cancelado.
    #[must_use]
    pub fn new() -> Self {
        let (tx, _rx) = watch::channel(false);
        Self { tx: Arc::new(tx) }
    }

    /// Solicita o cancelamento. Repetir a chamada é inofensivo.
    pub fn cancel(&self) {
        self.tx.send_replace(true);
    }

    /// Informa se o cancelamento já foi solicitado.
    #[must_use]
    pub fn is_cancelled(&self) -> bool {
        *self.tx.borrow()
    }

    /// Aguarda até que o cancelamento seja solicitado.
    pub async fn cancelled(&self) {
        let mut rx = self.tx.subscribe();
        if *rx.borrow() {
            return;
        }
        // `changed` só falha quando o emissor cai; neste caso o token já está
        // cancelado por definição (o emissor vive enquanto o token existe).
        while rx.changed().await.is_ok() {
            if *rx.borrow() {
                return;
            }
        }
    }
}

impl Default for CancelToken {
    fn default() -> Self {
        Self::new()
    }
}
