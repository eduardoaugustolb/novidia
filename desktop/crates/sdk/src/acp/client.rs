//! Cliente ACP (lado do editor) sobre JSON-RPC/stdio.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use serde_json::{Value, json};
use tokio::sync::{broadcast, oneshot};

use crate::error::{Result, SdkError};

use super::protocol::{
    ContentBlock, InitializeRequest, InitializeResponse, METHOD_AUTHENTICATE, METHOD_INITIALIZE,
    METHOD_SESSION_CANCEL, METHOD_SESSION_NEW, METHOD_SESSION_PROMPT,
    METHOD_SESSION_REQUEST_PERMISSION, METHOD_SESSION_UPDATE, NewSessionRequest,
    NewSessionResponse, PermissionDecision, PermissionRequest, PromptRequest, PromptResponse,
    SessionNotification,
};
use super::transport::SharedTransport;

/// Slot do handler de permissoes compartilhado entre cliente e leitor.
type HandlerSlot = Arc<Mutex<Option<Arc<dyn PermissionHandler>>>>;

/// Decide o que fazer com um pedido de permissao do agente.
#[async_trait]
pub trait PermissionHandler: Send + Sync {
    /// Resolve um pedido de permissao.
    async fn request_permission(&self, request: PermissionRequest) -> PermissionDecision;
}

/// Handler que rejeita todas as operacoes nao aprovadas.
#[derive(Clone, Copy, Debug, Default)]
pub struct DenyAllPermissions;

#[async_trait]
impl PermissionHandler for DenyAllPermissions {
    async fn request_permission(&self, _request: PermissionRequest) -> PermissionDecision {
        PermissionDecision::Reject
    }
}

/// Cliente ACP de um editor para um agente do harness.
pub struct AcpClient {
    transport: SharedTransport,
    next_id: AtomicU64,
    pending: Arc<Mutex<HashMap<u64, oneshot::Sender<Result<Value>>>>>,
    updates_tx: broadcast::Sender<SessionNotification>,
    updates_rx: broadcast::Receiver<SessionNotification>,
    handler: HandlerSlot,
    closed: Arc<AtomicBool>,
}

impl AcpClient {
    /// Conecta um cliente a um transporte ACP e inicia o leitor de mensagens.
    pub fn connect(transport: SharedTransport) -> Result<Self> {
        let pending: Arc<Mutex<HashMap<u64, oneshot::Sender<Result<Value>>>>> =
            Arc::new(Mutex::new(HashMap::new()));
        let handler: HandlerSlot = Arc::new(Mutex::new(None));
        let closed = Arc::new(AtomicBool::new(false));
        let (updates_tx, updates_rx) = broadcast::channel::<SessionNotification>(256);

        let reader = tokio::spawn(read_loop(
            transport.clone(),
            pending.clone(),
            handler.clone(),
            updates_tx.clone(),
            closed.clone(),
        ));

        let client = Self {
            transport,
            next_id: AtomicU64::new(1),
            pending,
            updates_tx,
            updates_rx,
            handler,
            closed,
        };
        client.spawn_guard(reader);
        Ok(client)
    }

    fn spawn_guard(&self, reader: tokio::task::JoinHandle<()>) {
        let closed = self.closed.clone();
        let pending = self.pending.clone();
        tokio::spawn(async move {
            let _ = reader.await;
            closed.store(true, Ordering::SeqCst);
            if let Ok(mut map) = pending.lock() {
                for (_, sender) in map.drain() {
                    let _ = sender.send(Err(SdkError::closed("conexao ACP encerrada")));
                }
            }
        });
    }

    /// Instala o handler de permissoes. Sem handler, pedidos sao rejeitados.
    pub fn set_permission_handler(&self, handler: Arc<dyn PermissionHandler>) {
        if let Ok(mut guard) = self.handler.lock() {
            *guard = Some(handler);
        }
    }

    /// Executa o handshake `initialize`.
    pub async fn initialize(&self) -> Result<InitializeResponse> {
        self.initialize_with(InitializeRequest {
            protocol_version: super::protocol::PROTOCOL_VERSION,
            client_capabilities: Some(json!({})),
        })
        .await
    }

    /// Executa o handshake `initialize` com capacidades customizadas.
    pub async fn initialize_with(&self, request: InitializeRequest) -> Result<InitializeResponse> {
        let value = self
            .request(METHOD_INITIALIZE, serde_json::to_value(request)?)
            .await?;
        Ok(serde_json::from_value(value)?)
    }

    /// Executa `authenticate` (a maioria dos agentes locais nao exige credencial).
    pub async fn authenticate(&self, method_id: Option<String>) -> Result<Value> {
        let params = match method_id {
            Some(method_id) => json!({ "methodId": method_id }),
            None => json!({}),
        };
        self.request(METHOD_AUTHENTICATE, params).await
    }

    /// Cria uma sessao ACP e devolve seu identificador.
    pub async fn new_session(&self, cwd: impl Into<String>) -> Result<String> {
        let request = NewSessionRequest {
            cwd: cwd.into(),
            mcp_servers: None,
        };
        let value = self
            .request(METHOD_SESSION_NEW, serde_json::to_value(request)?)
            .await?;
        let response: NewSessionResponse = serde_json::from_value(value)?;
        Ok(response.session_id)
    }

    /// Envia um prompt e aguarda o fim do turno.
    ///
    /// Os chunks de output continuam chegando por [`AcpClient::next_update`]
    /// enquanto o request esta em andamento.
    pub async fn prompt(
        &self,
        session_id: impl Into<String>,
        blocks: Vec<ContentBlock>,
    ) -> Result<PromptResponse> {
        let request = PromptRequest {
            session_id: session_id.into(),
            prompt: blocks,
        };
        let value = self
            .request(METHOD_SESSION_PROMPT, serde_json::to_value(request)?)
            .await?;
        Ok(serde_json::from_value(value)?)
    }

    /// Envia a notificacao de cancelamento da sessao.
    pub async fn cancel(&self, session_id: impl Into<String>) -> Result<()> {
        self.notify(
            METHOD_SESSION_CANCEL,
            json!({ "sessionId": session_id.into() }),
        )
        .await
    }

    /// Aguarda o proximo update de output da sessao.
    pub async fn next_update(&mut self) -> Option<SessionNotification> {
        loop {
            match self.updates_rx.recv().await {
                Ok(notification) => return Some(notification),
                Err(broadcast::error::RecvError::Closed) => return None,
                Err(broadcast::error::RecvError::Lagged(_)) => continue,
            }
        }
    }

    /// Cria uma assinatura independente do stream de updates, utilizavel
    /// enquanto um prompt esta em andamento.
    pub fn subscribe_updates(&self) -> broadcast::Receiver<SessionNotification> {
        self.updates_tx.subscribe()
    }

    /// Envia uma request JSON-RPC arbitraria (extensoes ACP).
    pub async fn request(&self, method: &str, params: Value) -> Result<Value> {
        if self.closed.load(Ordering::SeqCst) {
            return Err(SdkError::closed("cliente ACP encerrado"));
        }
        let id = self.next_id.fetch_add(1, Ordering::SeqCst);
        let (sender, receiver) = oneshot::channel();
        {
            let mut pending = self
                .pending
                .lock()
                .map_err(|_| SdkError::protocol("tabela de requests ACP corrompida"))?;
            pending.insert(id, sender);
        }
        let message = json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": method,
            "params": params,
        });
        if let Err(error) = self.transport.write(&message).await {
            if let Ok(mut pending) = self.pending.lock() {
                pending.remove(&id);
            }
            return Err(error);
        }
        match receiver.await {
            Ok(result) => result,
            Err(_) => Err(SdkError::closed("resposta ACP perdida")),
        }
    }

    /// Envia uma notificacao JSON-RPC.
    pub async fn notify(&self, method: &str, params: Value) -> Result<()> {
        let message = json!({
            "jsonrpc": "2.0",
            "method": method,
            "params": params,
        });
        self.transport.write(&message).await
    }

    /// Encerra o transporte e falha requests pendentes.
    pub async fn close(&self) -> Result<()> {
        self.closed.store(true, Ordering::SeqCst);
        if let Ok(mut pending) = self.pending.lock() {
            for (_, sender) in pending.drain() {
                let _ = sender.send(Err(SdkError::closed("cliente ACP encerrado")));
            }
        }
        self.transport.close().await
    }
}

async fn read_loop(
    transport: SharedTransport,
    pending: Arc<Mutex<HashMap<u64, oneshot::Sender<Result<Value>>>>>,
    handler: HandlerSlot,
    updates: broadcast::Sender<SessionNotification>,
    closed: Arc<AtomicBool>,
) {
    loop {
        let message = match transport.read().await {
            Ok(Some(message)) => message,
            Ok(None) => break,
            Err(error) => {
                tracing::debug!(%error, "transporte ACP encerrado");
                break;
            }
        };
        let Some(object) = message.as_object() else {
            tracing::warn!("mensagem ACP ignorada: nao e objeto JSON");
            continue;
        };
        let id = object.get("id").cloned();
        let method = object
            .get("method")
            .and_then(Value::as_str)
            .map(str::to_string);
        let params = object.get("params").cloned().unwrap_or(Value::Null);

        match (method, id) {
            (Some(method), Some(id)) => {
                handle_incoming_request(&transport, &method, id, params, &handler).await;
            }
            (Some(method), None) => {
                if method == METHOD_SESSION_UPDATE {
                    match serde_json::from_value::<SessionNotification>(params) {
                        Ok(notification) => {
                            let _ = updates.send(notification);
                        }
                        Err(error) => {
                            tracing::warn!(%error, "update ACP invalido");
                        }
                    }
                }
            }
            (None, Some(id)) => {
                let result = match object.get("error") {
                    Some(error) => Err(rpc_error(error)),
                    None => Ok(object.get("result").cloned().unwrap_or(Value::Null)),
                };
                let numeric_id = id.as_u64();
                if let Ok(mut pending) = pending.lock()
                    && let Some(numeric_id) = numeric_id
                    && let Some(sender) = pending.remove(&numeric_id)
                {
                    let _ = sender.send(result);
                }
            }
            (None, None) => {
                tracing::warn!("mensagem ACP ignorada: sem method nem id");
            }
        }
    }
    closed.store(true, Ordering::SeqCst);
    if let Ok(mut pending) = pending.lock() {
        for (_, sender) in pending.drain() {
            let _ = sender.send(Err(SdkError::closed("conexao ACP encerrada")));
        }
    }
}

async fn handle_incoming_request(
    transport: &SharedTransport,
    method: &str,
    id: Value,
    params: Value,
    handler: &HandlerSlot,
) {
    if method != METHOD_SESSION_REQUEST_PERMISSION {
        let error = json!({
            "jsonrpc": "2.0",
            "id": id,
            "error": { "code": -32601, "message": format!("metodo ACP desconhecido: {method}") },
        });
        let _ = transport.write(&error).await;
        return;
    }

    let request =
        serde_json::from_value::<PermissionRequest>(params).unwrap_or(PermissionRequest {
            session_id: String::new(),
            tool_call: None,
            options: Vec::new(),
        });
    let configured = handler
        .lock()
        .ok()
        .and_then(|guard| guard.as_ref().cloned());
    let decision = match configured {
        Some(handler) => handler.request_permission(request).await,
        None => PermissionDecision::Cancel,
    };
    let response = json!({
        "jsonrpc": "2.0",
        "id": id,
        "result": decision.to_result(),
    });
    let _ = transport.write(&response).await;
}

fn rpc_error(value: &Value) -> SdkError {
    let code = value.get("code").and_then(Value::as_i64).unwrap_or(-32000);
    let message = value
        .get("message")
        .and_then(Value::as_str)
        .unwrap_or("erro ACP sem mensagem")
        .to_string();
    SdkError::Rpc { code, message }
}
