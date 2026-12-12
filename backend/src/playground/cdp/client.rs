//! Cliente JSON-RPC sobre o WebSocket do DevTools — base do adaptador CDP.

use futures::{SinkExt, StreamExt};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use tokio::sync::{mpsc, oneshot, watch, Mutex as AsyncMutex};
use tokio_tungstenite::tungstenite::Message;

type PendingMap = Arc<Mutex<HashMap<u64, oneshot::Sender<Result<Value, String>>>>>;

#[derive(Debug, Clone)]
pub struct CdpEvent {
    pub session_id: Option<String>,
    pub method: String,
    pub params: Value,
}

pub struct CdpClient {
    sender: Arc<AsyncMutex<futures::stream::SplitSink<tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>, Message>>>,
    pending: PendingMap,
    next_id: Arc<Mutex<u64>>,
    events: Mutex<Option<mpsc::UnboundedReceiver<CdpEvent>>>,
    /// `true` quando a task de leitura termina (EOF/erro/close do peer).
    /// `watch` (não `Notify`) para que um `send` que comece depois do
    /// fechamento veja o sinal imediatamente, sem corrida com o drain.
    /// O emissor vive aqui (a task de leitura guarda um clone).
    _closed_tx: watch::Sender<bool>,
    closed_rx: watch::Receiver<bool>,
}

impl CdpClient {
    pub async fn connect(ws_url: &str) -> Result<Arc<Self>, String> {
        let (stream, _resp) = tokio_tungstenite::connect_async(ws_url)
            .await
            .map_err(|e| format!("falha ao conectar ao CDP: {e}"))?;
        let (sink, mut source) = stream.split();
        let (events_tx, events_rx) = mpsc::unbounded_channel::<CdpEvent>();
        let (closed_tx, closed_rx) = watch::channel(false);
        let client = Arc::new(CdpClient {
            sender: Arc::new(AsyncMutex::new(sink)),
            pending: Arc::new(Mutex::new(HashMap::new())),
            next_id: Arc::new(Mutex::new(0)),
            events: Mutex::new(Some(events_rx)),
            _closed_tx: closed_tx.clone(),
            closed_rx,
        });
        let pending2 = client.pending.clone();
        let events2 = events_tx;
        tokio::spawn(async move {
            while let Some(msg) = source.next().await {
                match msg {
                    Ok(Message::Text(text)) => {
                        let Ok(value) = serde_json::from_str::<Value>(&text) else { continue };
                        let id = value.get("id").and_then(|v| v.as_u64());
                        if let Some(id) = id {
                            let sender = pending2.lock().unwrap().remove(&id);
                            if let Some(sender) = sender {
                                let result = if let Some(error) = value.get("error") {
                                    Err(error.get("message").and_then(|m| m.as_str()).unwrap_or("erro CDP desconhecido").to_string())
                                } else {
                                    Ok(value.get("result").cloned().unwrap_or(Value::Null))
                                };
                                let _ = sender.send(result);
                            }
                            continue;
                        }
                        if let Some(method) = value.get("method").and_then(|m| m.as_str()) {
                            let event = CdpEvent {
                                session_id: value.get("sessionId").and_then(|s| s.as_str()).map(|s| s.to_string()),
                                method: method.to_string(),
                                params: value.get("params").cloned().unwrap_or(Value::Null),
                            };
                            let _ = events2.send(event);
                        }
                    }
                    Ok(Message::Close(_)) | Err(_) => break,
                    _ => {}
                }
            }
            // Sinaliza o fechamento ANTES de drenar: sends que acordem pelo
            // sinal removem a própria entrada; os que já estavam no rx
            // recebem o Err do drain.
            let _ = closed_tx.send(true);
            let mut pending = pending2.lock().unwrap();
            for (_, sender) in pending.drain() {
                let _ = sender.send(Err("conexão CDP encerrada".to_string()));
            }
        });
        Ok(client)
    }

    pub fn take_events(&self) -> Option<mpsc::UnboundedReceiver<CdpEvent>> {
        self.events.lock().unwrap().take()
    }

    pub fn is_closed(&self) -> bool {
        *self.closed_rx.borrow()
    }

    pub async fn send(&self, method: &str, params: Value, session_id: Option<&str>) -> Result<Value, String> {
        const CLOSED_ERR: &str = "conexão CDP encerrada";
        if self.is_closed() {
            return Err(CLOSED_ERR.to_string());
        }
        let id = {
            let mut next = self.next_id.lock().unwrap();
            *next += 1;
            *next
        };
        let (tx, rx) = oneshot::channel();
        self.pending.lock().unwrap().insert(id, tx);
        let mut msg = json!({"id": id, "method": method, "params": params});
        if let Some(session) = session_id {
            msg["sessionId"] = json!(session);
        }
        let text = msg.to_string();

        let mut closed_rx = self.closed_rx.clone();
        let write = async {
            let mut sink = self.sender.lock().await;
            sink.send(Message::Text(text.into())).await
        };
        tokio::select! {
            biased;
            _ = closed_rx.wait_for(|v| *v) => {
                self.pending.lock().unwrap().remove(&id);
                return Err(CLOSED_ERR.to_string());
            }
            write_res = write => {
                if let Err(e) = write_res {
                    self.pending.lock().unwrap().remove(&id);
                    return Err(format!("falha ao enviar CDP: {e}"));
                }
            }
        }

        tokio::select! {
            biased;
            _ = closed_rx.wait_for(|v| *v) => {
                self.pending.lock().unwrap().remove(&id);
                Err(CLOSED_ERR.to_string())
            }
            result = rx => result.unwrap_or_else(|_| Err("resposta CDP perdida".to_string())),
        }
    }
}
