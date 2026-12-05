//! Testes do cliente ACP contra um agente JSON-RPC em memoria.

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use novidia_sdk::acp::{
    AcpClient, AcpTransport, ChannelTransport, ContentBlock, PermissionDecision, PermissionHandler,
    PermissionRequest, SessionNotification,
};
use serde_json::{Value, json};

struct AllowOnce {
    calls: Arc<Mutex<usize>>,
}

#[async_trait]
impl PermissionHandler for AllowOnce {
    async fn request_permission(&self, request: PermissionRequest) -> PermissionDecision {
        assert_eq!(request.session_id, "sess-acp");
        *self.calls.lock().expect("contador") += 1;
        PermissionDecision::AllowOnce("allow-once".to_string())
    }
}

async fn run_agent(transport: Arc<ChannelTransport>) {
    while let Ok(Some(message)) = transport.read().await {
        let method = message
            .get("method")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let id = message.get("id").cloned();
        match method {
            "initialize" => {
                respond(
                    &transport,
                    id,
                    json!({
                        "protocolVersion": 1,
                        "agentInfo": { "name": "harness-teste", "version": "0.1.0" },
                        "agentCapabilities": {},
                        "authMethods": []
                    }),
                )
                .await;
            }
            "session/new" => {
                respond(
                    &transport,
                    id,
                    json!({ "sessionId": "sess-acp", "configOptions": [] }),
                )
                .await;
            }
            "session/prompt" => {
                transport
                    .write(&json!({
                        "jsonrpc": "2.0",
                        "method": "session/update",
                        "params": {
                            "sessionId": "sess-acp",
                            "update": {
                                "sessionUpdate": "agent_message_chunk",
                                "content": { "type": "text", "text": "parcial" }
                            }
                        }
                    }))
                    .await
                    .expect("envia update");

                transport
                    .write(&json!({
                        "jsonrpc": "2.0",
                        "id": 900,
                        "method": "session/request_permission",
                        "params": {
                            "sessionId": "sess-acp",
                            "toolCall": { "toolCallId": "call-1" },
                            "options": [
                                { "optionId": "allow-once", "name": "Allow once", "kind": "allow_once" }
                            ]
                        }
                    }))
                    .await
                    .expect("envia pedido de permissao");

                let decision = transport
                    .read()
                    .await
                    .expect("le resposta de permissao")
                    .expect("resposta de permissao");
                let outcome = &decision["result"]["outcome"];
                assert_eq!(outcome["outcome"], json!("selected"));
                assert_eq!(outcome["optionId"], json!("allow-once"));

                respond(&transport, id, json!({ "stopReason": "end_turn" })).await;
            }
            "session/cancel" => {
                // Notificacao: sem resposta.
            }
            _ => {
                if let Some(id) = id {
                    respond(&transport, Some(id), json!({ "stopReason": "end_turn" })).await;
                }
            }
        }
    }
}

async fn respond(transport: &Arc<ChannelTransport>, id: Option<Value>, result: Value) {
    let Some(id) = id else { return };
    transport
        .write(&json!({ "jsonrpc": "2.0", "id": id, "result": result }))
        .await
        .expect("envia resposta");
}

#[tokio::test]
async fn fluxo_completo_acp_com_permissao_e_chunk_de_output() {
    let (editor_side, agent_side) = ChannelTransport::pair();
    let agent_side = Arc::new(agent_side);
    let agent = tokio::spawn(run_agent(agent_side.clone()));

    let client = AcpClient::connect(Arc::new(editor_side)).expect("cliente ACP");
    let calls = Arc::new(Mutex::new(0_usize));
    client.set_permission_handler(Arc::new(AllowOnce {
        calls: calls.clone(),
    }));

    let initialize = client.initialize().await.expect("initialize");
    assert_eq!(initialize.protocol_version, 1);
    assert_eq!(
        initialize.agent_info.expect("agent info").name,
        "harness-teste"
    );

    let session_id = client
        .new_session("/tmp/projeto")
        .await
        .expect("session/new");
    assert_eq!(session_id, "sess-acp");

    let mut updates = client.subscribe_updates();
    let prompt = client.prompt(session_id.clone(), vec![ContentBlock::text("ola")]);
    tokio::pin!(prompt);

    let mut chunk: Option<String> = None;
    let response = loop {
        tokio::select! {
            response = &mut prompt => break response.expect("prompt"),
            update = updates.recv() => {
                if let Ok(notification) = update {
                    let SessionNotification { ref update, .. } = notification;
                    chunk = update.text().map(str::to_string);
                }
            }
        }
    };

    assert_eq!(response.stop_reason, "end_turn");
    if chunk.is_none()
        && let Ok(notification) = updates.try_recv()
    {
        chunk = notification.update.text().map(str::to_string);
    }
    assert_eq!(chunk.as_deref(), Some("parcial"));
    assert_eq!(*calls.lock().expect("contador"), 1);

    client.close().await.expect("fecha cliente");
    agent.abort();
}
